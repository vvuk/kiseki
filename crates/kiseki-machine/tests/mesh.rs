// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Bed mesh on the simulator, in virtual time (`docs/host-architecture.md`,
//! "Bed mesh"): the Voron Trident example (switch probe on the toolhead
//! board, three Z motors) and the Ender 3 example (eddy probe, static
//! readings) measure an injected non-planar bed; compensated moves follow
//! the mesh within the stated bound; fade; limits; lifetime; every failure
//! path.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

mod common;
use common::*;
use kiseki_config::{Axis, PrinterConfig};
use kiseki_machine::sim::{BedSurface, SimOptions, SimPrinter};
use kiseki_machine::*;
use std::time::Duration;

fn text(name: &str) -> String {
    std::fs::read_to_string(root().join("printers").join(name)).unwrap()
}

fn trident(test: &str, edit: impl Fn(String) -> String) -> PrinterConfig {
    config_text(test, &edit(text("trident-octopus-ebb36.kdl")))
}

fn ender(test: &str, edit: impl Fn(String) -> String) -> PrinterConfig {
    config_text(test, &edit(text("ender3-skr-mini.kdl")))
}

/// Motor-frame Z minus the simulator's physical Z (homing on the probe
/// sets the frame from the bed under the probe, so they differ by a
/// constant): from a Z stepper's position at rest.
fn frame(m: &Machine, cfg: &PrinterConfig, sim: &SimPrinter) -> f64 {
    let i = cfg
        .steppers
        .iter()
        .position(|s| s.role.moves(Axis::Z))
        .unwrap();
    m.position().motors[i].mm - sim.toolhead()[2]
}

/// A bowl, a twist and bumps over a bed centred at `c` with half-width `r`.
fn surface(c: (f64, f64), r: f64, bowl: f64, twist: f64, bumps: f64) -> BedSurface {
    BedSurface {
        centre: c,
        radius: r,
        bowl,
        twist,
        bumps,
        bump_count: 6,
        bump_width: r / 4.0,
        bump_seed: 7,
    }
}

const TILT: [f64; 3] = [0.0, 0.0004, -0.0003];

fn so(start: [f64; 3], s: BedSurface, noise: f64) -> SimOptions {
    SimOptions {
        bed_tilt: TILT,
        bed_surface: s,
        probe_noise: noise,
        ..sim_opts(start)
    }
}

/// The gap the injected bed adds at bed X/Y (a larger gap is a lower
/// bed).
fn gap(o: &SimOptions, x: f64, y: f64) -> f64 {
    o.bed_tilt[0] + o.bed_tilt[1] * x + o.bed_tilt[2] * y + o.bed_surface.gap(x, y)
}

fn calibrate(m: &Machine) -> (Result<BedMesh, MachineError>, Vec<MeshEvent>) {
    let mut ev = Vec::new();
    let r = m.bed_mesh_calibrate(&mut |e| {
        println!("{e:?}");
        ev.push(e.clone());
    });
    (r, ev)
}

/// Every grid value plus the injected gap at its point is one constant
/// (the mesh is the negated bed shape up to its zero shift): the spread
/// of those sums.
fn shape_error(mesh: &BedMesh, o: &SimOptions) -> f64 {
    let mut v = Vec::new();
    for j in 0..mesh.count.1 {
        for i in 0..mesh.count.0 {
            let (x, y) = mesh.point(i, j);
            v.push(mesh.z[j * mesh.count.0 + i] + gap(o, x, y));
        }
    }
    let hi = v.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let lo = v.iter().copied().fold(f64::INFINITY, f64::min);
    hi - lo
}

fn trident_up(
    test: &str,
    s: BedSurface,
    noise: f64,
) -> (PrinterConfig, SimOptions, Machine, SimPrinter) {
    let cfg = trident(test, |t| t);
    let o = so([150.0, 150.0, 50.0], s, noise);
    let (m, sim) = bring_up(&cfg, &o);
    m.home(&[]).unwrap();
    (cfg, o, m, sim)
}

fn trident_surface() -> BedSurface {
    surface((150.0, 150.0), 150.0, 0.25, 0.1, 0.03)
}

#[test]
fn switch_probe_mesh_matches_the_surface_and_moves_follow_it() {
    let (cfg, o, m, sim) = trident_up("follow", trident_surface(), 0.002);
    let (r, ev) = calibrate(&m);
    let mesh = r.unwrap();
    println!("{}", mesh.dump());
    assert_eq!(ev.len(), 25);
    // Serpentine: the second row starts at the right.
    let MeshEvent::Point { bed, .. } = &ev[5];
    assert_eq!(*bed, (270.0, 90.0));
    // Matches the injected surface within the probe noise (uniform
    // +-0.002 per descent, mean of 2) and a Z microstep.
    let us = 1.0 / spm(&cfg, Axis::Z);
    let err = shape_error(&mesh, &o);
    println!("shape error {err:.5} mm (microstep {us})");
    assert!(err <= 2.0 * 0.002 + 2.0 * us, "{err}");
    // Zero at the nozzle's homing point.
    assert!(mesh.at(150.0, 150.0).abs() < 1e-12);
    assert!(mesh.stats.range > 0.2 && mesh.stats.range < 1.0);
    let (_, active) = m.bed_mesh().unwrap();
    assert!(active);
    // A long diagonal at the first-layer height: sample the physical
    // toolhead while it moves; the motors follow Z + mesh within the
    // tolerance (and a microstep of each axis times the slope).
    m.move_to([Some(30.0), Some(30.0), Some(0.2)], 100.0)
        .unwrap();
    let p = m.position().toolhead;
    assert!(
        (p[2].unwrap() - 0.2).abs() < 1e-6,
        "logical Z reported: {p:?}"
    );
    let c = frame(&m, &cfg, &sim);
    let samples = std::thread::scope(|s| {
        let h = m
            .clock()
            .spawn_scoped(s, "sampler", || {
                let mut v = Vec::new();
                for _ in 0..1500 {
                    v.push(sim.toolhead());
                    m.clock().sleep(Duration::from_millis(2));
                }
                v
            })
            .unwrap();
        m.queue_move([Some(270.0), Some(270.0), None], None, 150.0)
            .unwrap();
        m.wait_idle().unwrap();
        h.join().unwrap()
    });
    let tol = cfg.bed_mesh.as_ref().unwrap().tolerance;
    let mut worst = 0.0f64;
    let mut n = 0;
    for t in &samples {
        if t[0] < 31.0 || t[0] > 269.0 {
            continue;
        }
        n += 1;
        worst = worst.max((t[2] + c - (0.2 + mesh.at(t[0], t[1]))).abs());
    }
    let xy_us = 1.0 / spm(&cfg, Axis::X);
    println!("diagonal: {n} samples, worst {worst:.5} mm (bound {tol} + {us} + slope x {xy_us})");
    assert!(n > 200, "{n}");
    assert!(worst <= tol + us + 0.01 * xy_us + 1e-6, "{worst}");
    // Fade: half way between fade-start 1 and fade-end 10 half the mesh,
    // above the end none.
    for (z, f) in [(5.5, 0.5), (12.0, 0.0), (0.5, 1.0)] {
        m.move_to([Some(40.0), Some(250.0), Some(z)], 100.0)
            .unwrap();
        let t = sim.toolhead();
        let want = z + f * mesh.at(40.0, 250.0);
        assert!((t[2] + c - want).abs() <= us, "Z{z}: {} vs {want}", t[2]);
        // The instantaneous view is from whole microsteps: within one.
        assert!((m.position().toolhead[2].unwrap() - z).abs() <= us);
        assert!((m.queued_pose().unwrap()[2] - z).abs() < 1e-6);
    }
    // The mirror stayed bit-exact through all of it (a mismatch faults).
    assert_eq!(m.state(), State::Ready);
    m.shutdown().unwrap();
    sim.stop();
}

#[test]
fn eddy_probe_mesh_matches_the_surface_and_moves_follow_it() {
    let cfg = ender("eddy", |t| t);
    let s = surface((117.5, 117.5), 117.5, 0.3, 0.1, 0.03);
    let o = so([30.0, 25.0, 12.0], s, 0.0);
    let (m, sim) = bring_up(&cfg, &o);
    m.home(&[]).unwrap();
    let (r, ev) = calibrate(&m);
    let mesh = r.unwrap();
    println!("{}", mesh.dump());
    assert_eq!(ev.len(), 25);
    let us = 1.0 / spm(&cfg, Axis::Z);
    let err = shape_error(&mesh, &o);
    println!("shape error {err:.5} mm");
    // Static readings: the simulated chip's noise averaged over 2 x 100 ms
    // and the calibration fit (RMS well under 5 µm).
    assert!(err <= 0.01, "{err}");
    m.move_to([Some(20.0), Some(20.0), Some(0.2)], 100.0)
        .unwrap();
    let c = frame(&m, &cfg, &sim);
    m.move_to([Some(215.0), Some(215.0), Some(0.2)], 100.0)
        .unwrap();
    let t = sim.toolhead();
    assert!(
        (t[2] + c - (0.2 + mesh.at(215.0, 215.0))).abs() <= us + 1e-9,
        "{t:?} {c}"
    );
    // The nozzle's gap to the injected bed: 0.2 above it relative to the
    // homing point everywhere the mesh was measured (shape error and the
    // interpolation of the bumps between points aside: at grid points).
    let g = |x: f64, y: f64| sim_gap_at(&m, &sim, &o, x, y);
    let g0 = g(117.5, 117.5);
    for (x, y) in [(20.0, 20.0), (215.0, 20.0), (68.75, 166.25)] {
        let d = g(x, y) - g0;
        assert!(d.abs() <= 0.01 + 2.0 * us, "X{x} Y{y}: {d}");
    }
    assert_eq!(m.state(), State::Ready);
    m.shutdown().unwrap();
    sim.stop();
}

/// The nozzle's physical gap to the injected bed with the nozzle moved to
/// X/Y at logical Z0.2 (offset 0 on the Ender: coil over the nozzle).
fn sim_gap_at(m: &Machine, sim: &SimPrinter, o: &SimOptions, x: f64, y: f64) -> f64 {
    m.move_to([Some(x), Some(y), Some(0.2)], 100.0).unwrap();
    sim.toolhead()[2] + gap(o, x, y)
}

#[test]
fn lifetime_homing_z_discards_it_x_keeps_it_unhomed_suspends_it() {
    let (_cfg, _o, m, sim) = trident_up("lifetime", trident_surface(), 0.0);
    calibrate(&m).0.unwrap();
    m.home(&[Axis::X]).unwrap();
    assert!(m.bed_mesh().unwrap().1, "X homing keeps the mesh in force");
    m.disable().unwrap();
    assert_eq!(m.bed_mesh().map(|x| x.1), Some(false), "held, not in force");
    m.enable().unwrap();
    m.home(&[]).unwrap();
    assert!(m.bed_mesh().is_none(), "Z homing discards it");
    calibrate(&m).0.unwrap();
    assert!(m.bed_mesh_clear().unwrap());
    assert!(!m.bed_mesh_clear().unwrap());
    m.shutdown().unwrap();
    sim.stop();
}

#[test]
fn logical_limits_hold_and_motors_may_go_below_the_trigger_height() {
    let (_cfg, _o, m, sim) = trident_up("limits", trident_surface(), 0.0);
    let mesh = calibrate(&m).0.unwrap();
    // A low corner: the motors go below position-min 0 there while the
    // logical Z stays inside the limits.
    let (x, y) = (30.0, 30.0);
    assert!(mesh.at(x, y) < -0.1, "{}", mesh.at(x, y));
    m.move_to([Some(x), Some(y), Some(0.05)], 100.0).unwrap();
    assert!(sim.toolhead()[2] < 0.0);
    // Logical Z below position-min is refused as without a mesh.
    let r = m.queue_move([None, None, Some(-0.1)], None, 10.0);
    assert!(matches!(r, Err(MachineError::OutOfLimits { .. })), "{r:?}");
    m.shutdown().unwrap();
    sim.stop();
}

#[test]
fn refusals_leave_no_mesh() {
    let cfg = trident("refuse", |t| t);
    let o = so([150.0, 150.0, 50.0], trident_surface(), 0.0);
    let (m, sim) = bring_up(&cfg, &o);
    let (r, _) = calibrate(&m);
    assert!(matches!(r, Err(MachineError::NotHomed { .. })), "{r:?}");
    m.home(&[]).unwrap();
    m.queue_move([Some(100.0), Some(100.0), None], None, 50.0)
        .unwrap();
    let (r, _) = calibrate(&m);
    assert!(
        matches!(&r, Err(MachineError::Refused(s)) if s.contains("queued")),
        "{r:?}"
    );
    m.wait_idle().unwrap();
    assert!(m.bed_mesh().is_none());
    m.shutdown().unwrap();
    sim.stop();
    // A config without a bed mesh.
    let cfg = config("corexy-4z-ebb36.kdl");
    let (m, sim) = bring_up(&cfg, &sim_opts([150.0, 150.0, 50.0]));
    m.home(&[]).unwrap();
    let (r, _) = calibrate(&m);
    assert!(
        matches!(&r, Err(MachineError::Refused(s)) if s.contains("no `bed-mesh`")),
        "{r:?}"
    );
    m.shutdown().unwrap();
    sim.stop();
}

#[test]
fn a_bed_beyond_max_range_is_refused_and_the_old_mesh_stays() {
    let cfg = trident("range", |t| t.replace("max-range 1 ", "max-range 0.5 "));
    let o = so(
        [150.0, 150.0, 50.0],
        surface((150.0, 150.0), 150.0, 0.2, 0.0, 0.0),
        0.0,
    );
    let (m, sim) = bring_up(&cfg, &o);
    m.home(&[]).unwrap();
    let small = calibrate(&m).0.unwrap();
    // The bed knocked badly out of level under the running printer: a
    // point beyond max-range is refused at once, the earlier mesh stays.
    sim.set_bed_tilt([0.0, 0.004, 0.0]);
    let (r, ev) = calibrate(&m);
    println!("{r:?} after {} points", ev.len());
    assert!(ev.len() < 25);
    assert!(
        matches!(&r, Err(MachineError::Mesh(s)) if s.contains("max-range") && s.contains("no mesh applied")),
        "{r:?}"
    );
    assert_eq!(m.bed_mesh().unwrap().0, small, "the earlier mesh stays");
    assert_eq!(m.state(), State::Ready);
    m.shutdown().unwrap();
    sim.stop();
}

#[test]
fn whole_mesh_range_check() {
    // Each point within max-range of the reference, the whole mesh not:
    // a tilt of +-0.4 mm across the region with max-range 0.6.
    let cfg = trident("range3", |t| t.replace("max-range 1 ", "max-range 0.6 "));
    let mut o = so([150.0, 150.0, 50.0], BedSurface::default(), 0.0);
    o.bed_tilt = [0.0, 0.4 / 120.0, 0.0];
    let (m, sim) = bring_up(&cfg, &o);
    m.home(&[]).unwrap();
    let (r, ev) = calibrate(&m);
    assert_eq!(ev.len(), 25);
    assert!(
        matches!(&r, Err(MachineError::Mesh(s)) if s.contains("range") && s.contains("more than max-range 0.6")),
        "{r:?}"
    );
    assert!(m.bed_mesh().is_none());
    m.shutdown().unwrap();
    sim.stop();
}

#[test]
fn noisy_probe_is_refused() {
    let (_cfg, _o, m, sim) = trident_up("noise", trident_surface(), 0.03);
    let (r, _) = calibrate(&m);
    assert!(
        matches!(&r, Err(MachineError::Mesh(s)) if s.contains("sample-tolerance")),
        "{r:?}"
    );
    assert!(m.bed_mesh().is_none());
    assert_eq!(m.state(), State::Ready);
    m.shutdown().unwrap();
    sim.stop();
}

#[test]
fn abort_stops_the_measurement() {
    let (_cfg, _o, m, sim) = trident_up("abort", trident_surface(), 0.0);
    let r = std::thread::scope(|s| {
        let h = m
            .clock()
            .spawn_scoped(s, "mesh", || m.bed_mesh_calibrate(&mut |_| {}))
            .unwrap();
        m.clock().sleep(Duration::from_millis(3000));
        m.abort();
        h.join().unwrap()
    });
    assert!(
        matches!(&r, Err(MachineError::Faulted(s)) if s.contains("abort")),
        "{r:?}"
    );
    assert!(m.bed_mesh().is_none());
    let _ = m.shutdown();
    sim.stop();
}

#[test]
fn eddy_failures() {
    // (Uncalibrated cannot be reached here: Z homing refuses without a
    // calibration, and the mesh needs Z homed.)
    let cfg = ender("eddy-far", |t| t);
    let o = so([30.0, 25.0, 12.0], BedSurface::default(), 0.0);
    let (m, sim) = bring_up(&cfg, &o);
    m.home(&[]).unwrap();
    // A coil that sees nothing (amplitude error) mid-run: refused, no mesh.
    sim.probe().unwrap().lock().unwrap().fault = kiseki_sim::SimProbeFault::Amplitude;
    let (r, _) = calibrate(&m);
    println!("{r:?}");
    assert!(
        matches!(&r, Err(MachineError::Mesh(s)) if s.contains("no mesh applied")),
        "{r:?}"
    );
    assert!(m.bed_mesh().is_none());
    sim.probe().unwrap().lock().unwrap().fault = kiseki_sim::SimProbeFault::None;
    // A bed far below the reading height at one corner: above the
    // calibrated range (or beyond max-range).
    sim.set_bed_tilt([0.0, 0.03, 0.0]);
    let (r, ev) = calibrate(&m);
    println!("{r:?} after {}", ev.len());
    assert!(
        matches!(&r, Err(MachineError::Mesh(s)) if s.contains("no mesh applied")),
        "{r:?}"
    );
    assert!(m.bed_mesh().is_none());
    assert_eq!(m.state(), State::Ready);
    m.shutdown().unwrap();
    sim.stop();
}
