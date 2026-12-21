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

use crate::common;
use common::*;
use kiseki_config::{Axis, PrinterConfig};
use kiseki_machine::sim::{BedSurface, SimOptions, SimPrinter};
use kiseki_machine::*;
use std::time::Duration;

fn text(name: &str) -> String {
    std::fs::read_to_string(
        root()
            .join(if name.starts_with("corexy") || name.starts_with("sovol") {
                "configs/sim"
            } else {
                "configs/printers"
            })
            .join(name),
    )
    .unwrap()
}

fn trident(test: &str, edit: impl Fn(String) -> String) -> PrinterConfig {
    config_text(test, &edit(offset_probe(text("trident-manta-ebb36.kdl"))))
}

/// The Trident with its probe 25 mm behind the nozzle (a stock Trident's
/// inductive probe; the real printer's probe is at the nozzle), Z homed at
/// the bed centre, Z limited to 0.., the mesh over X/Y 30..270 and the
/// probing lift and samples these scenarios were tuned for: the mesh's
/// probe-offset handling is what most of them test.
fn offset_probe(t: String) -> String {
    let edits = [
        ("    probe-offset x=0 y=0\n", "    probe-offset x=0 y=25\n"),
        ("    position-min -0.5\n", "    position-min 0\n"),
        ("        position -0.2\n", "        position 0\n"),
        (
            "        xy-position 150 100\n",
            "        xy-position 150 150\n",
        ),
        ("    min 10 40\n", "    min 30 30\n"),
        ("    max 290 240\n", "    max 270 270\n"),
        ("    fade-start 0 ", "    fade-start 1 "),
        ("    lift 5 ", "    lift 10 "),
        ("    samples 3\n", "    samples 2\n"),
        ("    speed 200 ", "    speed 150 "),
    ];
    let mut out = t;
    for (from, to) in edits {
        assert!(out.contains(from), "{from}");
        out = out.replace(from, to);
    }
    out
}

fn ender(test: &str, edit: impl Fn(String) -> String) -> PrinterConfig {
    config_text(test, &edit(text("ender3-skr-mini-test-fixture.kdl")))
}

/// Motor-frame Z minus the simulator's physical Z (homing on the probe
/// sets the frame from the bed under the probe, so they differ by a
/// constant): from a Z stepper's position at rest.
fn frame(m: &Machine, cfg: &PrinterConfig, sim: &SimPrinter) -> f64 {
    let i = cfg
        .steppers
        .iter()
        .position(|s| crate::common::role_moves(s.drives, Axis::Z))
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
    let MeshEvent::Point { bed, .. } = &ev[5] else {
        panic!("{:?}", ev[5]);
    };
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
    // The reported position comes from the motors' whole microsteps with the
    // mesh removed, so it is the target within half a Z microstep.
    let p = m.position().toolhead;
    assert!(
        (p[2].unwrap() - 0.2).abs() <= us / 2.0 + 1e-9,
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
    // 25 grid points and the zero reading at the homing point.
    assert_eq!(ev.len(), 26);
    assert!(matches!(ev[25], MeshEvent::Reference { .. }));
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
fn noisy_eddy_probe_is_refused() {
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
    sim.eddy_probe().unwrap().lock().unwrap().fault = kiseki_sim::SimEddyProbeFault::Amplitude;
    // Long enough for the device's latest sample to be an erroring one
    // when the first guarded move (the descent) arms: a refusal. (A first
    // erroring sample after the arm is a failure during the travel: a
    // fault, `tests/integration/eddy_guard.rs`.)
    m.clock().sleep(Duration::from_millis(100));
    let (r, _) = calibrate(&m);
    println!("{r:?}");
    assert!(
        matches!(&r, Err(MachineError::Mesh(s)) if s.contains("no mesh applied")),
        "{r:?}"
    );
    assert!(m.bed_mesh().is_none());
    sim.eddy_probe().unwrap().lock().unwrap().fault = kiseki_sim::SimEddyProbeFault::None;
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

/// The cruise speed along a long compensated diagonal (the physical
/// toolhead sampled every millisecond): the split points must not slow
/// it (their corners are tiny), with the mesh as without.
#[test]
fn split_points_do_not_slow_a_long_move() {
    let (cfg, _o, m, sim) = trident_up("dips", trident_surface(), 0.0);
    let mesh = calibrate(&m).0.unwrap();
    let pieces = mesh
        .split([30.0, 30.0, 0.2, 0.0], [270.0, 270.0, 0.2, 0.0])
        .len();
    let feed = 150.0;
    let run = |m: &Machine| {
        m.move_to([Some(30.0), Some(30.0), Some(0.2)], 100.0)
            .unwrap();
        let samples = std::thread::scope(|s| {
            let h = m
                .clock()
                .spawn_scoped(s, "sampler", || {
                    let mut v = Vec::new();
                    for _ in 0..2500 {
                        v.push((m.clock().now(), sim.toolhead()));
                        m.clock().sleep(Duration::from_millis(1));
                    }
                    v
                })
                .unwrap();
            m.queue_move([Some(270.0), Some(270.0), None], None, feed)
                .unwrap();
            m.wait_idle().unwrap();
            h.join().unwrap()
        });
        // Speed over 20 ms windows inside the cruise (well past the
        // acceleration ramps: 150 mm/s at 3000 mm/s^2 takes 3.75 mm). The
        // sampled positions are quantised to a microstep of each motor, so
        // a window's distance is off by up to about 0.018 mm: 20 ms keeps
        // that below 1 mm/s (5 ms windows read up to 2.5 mm/s low or high,
        // depending on where the samples fall).
        let mut lo = f64::INFINITY;
        for w in samples.windows(21) {
            let (t0, a) = w[0];
            let (t1, b) = w[20];
            if a[0] < 40.0 || b[0] > 260.0 {
                continue;
            }
            let d = ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt();
            lo = lo.min(d / t1.duration_since(t0).as_secs_f64());
        }
        lo
    };
    let with = run(&m);
    let before = m.mesh_readout();
    m.move_to([None, None, Some(5.0)], 100.0).unwrap();
    m.bed_mesh_clear().unwrap();
    assert!(before.is_some());
    let without = run(&m);
    println!(
        "diagonal at {feed} mm/s in {pieces} pieces: least cruise speed {with:.2} mm/s with the mesh, {without:.2} without (XY microstep {:.5} mm)",
        1.0 / spm(&cfg, Axis::X)
    );
    assert!(pieces >= 4, "{pieces}");
    // 20 ms windows, positions to a microstep: up to about 1 mm/s of noise.
    assert!(with >= without - 1.0, "{with} vs {without}");
    assert!(with >= 0.99 * feed, "{with}");
    m.shutdown().unwrap();
    sim.stop();
}

/// Junctions of a compensated line through the lookahead (the pieces with
/// the per-axis limits of the machine's move planning): the least
/// junction speed and the largest Z velocity step, on a sane mesh (0.002
/// slope changes, no slowdown) and on a steep, fine one (5 mm cells,
/// +-0.05 mm roughness), where the Z step is held to the Z axis'
/// allowance.
#[test]
fn mesh_kinks_hold_the_z_velocity_step_to_the_z_axis() {
    use kiseki_machine::lookahead::{Cornering, MoveSpec, junction_speed, plan};
    let cfg = trident("kinks", |t| t);
    let k = &cfg.kinematics;
    let z = cfg.axis(Axis::Z);
    let mut c = Cornering::from_square_corner(k.square_corner_velocity, k.max_accel, 1.0);
    let z_jump = k.square_corner_velocity * (z.max_accel / k.max_accel).sqrt();
    let spec = |a: [f64; 4], b: [f64; 4], feed: f64| {
        let mut m = MoveSpec::line(a, b, feed, k.max_accel)?;
        m.v_max = m.v_max.min(k.max_velocity);
        for ax in Axis::ALL {
            let s = m.dir[ax.index()].abs();
            if s > 1e-12 {
                m.v_max = m.v_max.min(cfg.axis(ax).max_velocity / s);
                m.accel = m.accel.min(cfg.axis(ax).max_accel / s);
            }
        }
        Some(m)
    };
    let junctions = |mesh: &BedMesh, c: &Cornering, feed: f64| {
        let (a, b) = ([0.0, 150.0, 0.2, 0.0], [300.0, 150.0, 0.2, 0.0]);
        let mut pts = vec![mesh.to_motor([a[0], a[1], a[2]])];
        for t in mesh.split(a, b) {
            pts.push(mesh.to_motor([0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t)));
        }
        let mut ms: Vec<MoveSpec> = Vec::new();
        for w in pts.windows(2) {
            let p = |q: [f64; 3]| [q[0], q[1], q[2], 0.0];
            if let Some(mut m) = spec(p(w[0]), p(w[1]), feed) {
                m.v_junction = ms.last().map_or(0.0, |q| junction_speed(q, &m, c));
                ms.push(m);
            }
        }
        let sp = plan(&ms, 0.0);
        // Interior junctions in the cruise (away from both ends).
        let (mut lo, mut step) = (f64::INFINITY, 0.0f64);
        for i in 1..ms.len() {
            let x = ms[i].start[0];
            if !(20.0..=280.0).contains(&x) {
                continue;
            }
            let v = sp[i].entry;
            lo = lo.min(v);
            step = step.max(v * (ms[i].dir[2] - ms[i - 1].dir[2]).abs());
        }
        (ms.len(), lo, step)
    };
    let grid = |n: usize, f: &dyn Fn(usize, usize) -> f64| {
        let mut v = Vec::new();
        for j in 0..n {
            for i in 0..n {
                v.push(f(i, j));
            }
        }
        BedMesh::new(
            (30.0, 30.0),
            (270.0, 270.0),
            (n, n),
            v,
            (150.0, 150.0),
            (1.0, 10.0),
            0.005,
        )
        .unwrap()
    };
    // Sane: 60 mm cells, slope +-0.001 alternating (a 0.002 change at
    // every grid line).
    let sane = grid(5, &|i, _| if i % 2 == 1 { 0.06 } else { 0.0 });
    // Steep: 49 x 49 points (5 mm cells), pseudo-random +-0.05 mm.
    let steep = grid(49, &|i, j| {
        let h = (i * 7919 + j * 104_729) % 1000;
        0.05 * (h as f64 / 500.0 - 1.0)
    });
    let feed = 150.0;
    for (name, mesh) in [("sane", &sane), ("steep", &steep)] {
        let mut free = c;
        free.z_jump = f64::INFINITY;
        let (_, lo0, st0) = junctions(mesh, &free, feed);
        c.z_jump = z_jump;
        let (n, lo, st) = junctions(mesh, &c, feed);
        println!(
            "{name}: {n} pieces at {feed} mm/s; vector cornering only: least junction {lo0:.1} mm/s, largest Z step {st0:.3} mm/s; with the Z limit {z_jump:.3} mm/s: least junction {lo:.1}, largest Z step {st:.3}"
        );
        assert!(st <= z_jump + 1e-9, "{name}: {st}");
        if name == "sane" {
            assert!((lo - feed).abs() < 1e-6, "sane mesh slowed: {lo}");
        } else {
            assert!(st0 > z_jump, "the steep mesh should need the limit: {st0}");
        }
    }
}

/// The physical nozzle-bed gap at logical Z0.2: with the mesh at each of
/// `points` (grid points: no interpolation error) and without it at the
/// nozzle's homing point `reference` must all be the same; and the mesh
/// on vs off at the reference itself. Returns the worst difference over
/// `points` and the difference at the reference (where a mesh read directly
/// there differs by the interpolation error of the grid).
fn physical_zero(
    m: &Machine,
    sim: &SimPrinter,
    o: &SimOptions,
    reference: (f64, f64),
    points: &[(f64, f64)],
) -> (f64, f64) {
    let g = |x: f64, y: f64| {
        m.move_to([Some(x), Some(y), Some(0.2)], 100.0).unwrap();
        sim.toolhead()[2] + gap(o, x, y)
    };
    let on_ref = g(reference.0, reference.1);
    let on: Vec<f64> = points.iter().map(|p| g(p.0, p.1)).collect();
    m.move_to([None, None, Some(5.0)], 100.0).unwrap();
    assert!(m.bed_mesh_clear().unwrap());
    let off_ref = g(reference.0, reference.1);
    println!(
        "gap at the homing point: mesh on {on_ref:.5}, off {off_ref:.5}; elsewhere with the mesh {on:?}"
    );
    let mut worst = 0.0f64;
    for v in on {
        worst = worst.max((v - off_ref).abs());
    }
    (worst, (on_ref - off_ref).abs())
}

#[test]
fn switch_probe_zero_is_physical() {
    let (cfg, o, m, sim) = trident_up("zero", trident_surface(), 0.0);
    let mesh = calibrate(&m).0.unwrap();
    let off = cfg.probe_xy_offset();
    // Grid points are bed points; the nozzle is over them at that X/Y.
    let pts: Vec<(f64, f64)> = [(0, 0), (4, 0), (2, 2), (0, 4), (4, 4), (1, 3)]
        .iter()
        .map(|&(i, j)| mesh.point(i, j))
        .collect();
    let us = 1.0 / spm(&cfg, Axis::Z);
    let (w, at_ref) = physical_zero(&m, &sim, &o, mesh.reference, &pts);
    println!(
        "switch probe (offset {off:?}): worst gap difference {w:.5} mm, at the reference {at_ref:.5}"
    );
    // The reference is a grid point here: the zero is interpolation-free.
    assert!(w <= 3.0 * us && at_ref <= 3.0 * us, "{w} {at_ref}");
    m.shutdown().unwrap();
    sim.stop();
}

#[test]
fn eddy_probe_with_an_offset_zero_is_physical_and_applying_keeps_logical_z() {
    // The coil 20 mm behind the nozzle: points measured with the nozzle at
    // bed - offset, the zero at the nozzle's homing point xy - offset.
    let cfg = ender("eddy-offset", |t| {
        t.replace("offset x=0 y=0 ", "offset x=0 y=20 ")
    });
    assert_eq!(cfg.probe_xy_offset(), (0.0, 20.0));
    let s = surface((117.5, 117.5), 117.5, 0.3, 0.1, 0.03);
    let o = so([30.0, 25.0, 12.0], s, 0.0);
    let (m, sim) = bring_up(&cfg, &o);
    m.home(&[]).unwrap();
    let (r, _) = calibrate(&m);
    let mesh = r.unwrap();
    assert_eq!(mesh.reference, (117.5, 97.5));
    let err = shape_error(&mesh, &o);
    println!("{}shape error {err:.5}", mesh.dump());
    assert!(err <= 0.01, "{err}");
    // Applying moved Z so the logical Z is the lift height it measured at
    // (2.5, inside the fade): no jump for relative-Z G-code.
    // (To within the Z microstep the motors end on.)
    let us = 1.0 / spm(&cfg, Axis::Z);
    let lift = cfg.probing.height.z();
    let q = m.queued_pose().unwrap();
    assert!((q[2] - lift).abs() <= us, "{q:?}");
    let r = m.mesh_readout().unwrap();
    println!("{r:?}");
    assert!((r.logical_z - lift).abs() <= us, "{r:?}");
    assert!(
        (r.motor_z - r.logical_z - r.mesh * r.fade).abs() < 1e-6,
        "{r:?}"
    );
    assert!(
        r.mesh.abs() > 0.01,
        "the test wants a non-zero mesh here: {r:?}"
    );
    let pts: Vec<(f64, f64)> = [(0, 0), (4, 0), (2, 2), (1, 3)]
        .iter()
        .map(|&(i, j)| mesh.point(i, j))
        .collect();
    let (w, at_ref) = physical_zero(&m, &sim, &o, mesh.reference, &pts);
    println!(
        "eddy probe (offset 0, 20): worst gap difference {w:.5} mm over grid points, {at_ref:.5} at the off-grid reference"
    );
    // At the reference itself the mesh is the bilinear interpolation of
    // its grid, off by that interpolation's error there (about the shape
    // error), not by the zero.
    assert!(at_ref <= 0.01 + 2.0 * us, "{at_ref}");
    // The zero is one direct reading at the reference: grid points carry no
    // interpolation shift (they were 7.5 um off with an interpolated zero).
    assert!(w <= 0.002 + 2.0 * us, "{w}");
    m.shutdown().unwrap();
    sim.stop();
}

#[test]
fn a_mesh_needing_more_than_below_min_is_refused() {
    let cfg = trident("below", |t| {
        t.replace("max-range 1 ", "below-min 0.05\n    max-range 1 ")
    });
    assert_eq!(cfg.bed_mesh.as_ref().unwrap().below_min, 0.05);
    let o = so([150.0, 150.0, 50.0], trident_surface(), 0.0);
    let (m, sim) = bring_up(&cfg, &o);
    m.home(&[]).unwrap();
    let (r, _) = calibrate(&m);
    assert!(
        matches!(&r, Err(MachineError::Mesh(s)) if s.contains("below-min 0.05") && s.contains("no mesh applied")),
        "{r:?}"
    );
    assert!(m.bed_mesh().is_none());
    m.shutdown().unwrap();
    sim.stop();
}

#[test]
fn clearing_is_refused_while_moving_and_when_logical_z_would_leave_the_limits() {
    let (_cfg, _o, m, sim) = trident_up("clear-limits", trident_surface(), 0.0);
    let mesh = calibrate(&m).0.unwrap();
    // A low spot: motors below position-min 0 at logical Z0.05.
    let (x, y) = (30.0, 30.0);
    assert!(mesh.at(x, y) < -0.1);
    m.move_to([Some(x), Some(y), Some(0.05)], 100.0).unwrap();
    let motor_z = m.mesh_readout().unwrap().motor_z;
    assert!(motor_z < 0.0, "{motor_z}");
    let r = m.bed_mesh_clear();
    assert!(
        matches!(&r, Err(MachineError::Refused(s)) if s.contains("raise Z first")),
        "{r:?}"
    );
    assert!(m.bed_mesh().is_some(), "the mesh stays");
    // Raised, it clears.
    m.move_to([None, None, Some(5.0)], 100.0).unwrap();
    assert!(m.bed_mesh_clear().unwrap());
    // With motion queued it is refused (the mesh stays).
    calibrate(&m).0.unwrap();
    m.queue_move([Some(100.0), Some(100.0), None], None, 50.0)
        .unwrap();
    let r = m.bed_mesh_clear();
    assert!(
        matches!(&r, Err(MachineError::Refused(s)) if s.contains("queued")),
        "{r:?}"
    );
    m.wait_idle().unwrap();
    assert!(m.bed_mesh().is_some());
    m.shutdown().unwrap();
    sim.stop();
}

fn calibrate_area(m: &Machine, area: MeshArea) -> (Result<BedMesh, MachineError>, Vec<MeshEvent>) {
    let mut ev = Vec::new();
    let r = m.bed_mesh_calibrate_area(Some(area), &mut |e| {
        println!("{e:?}");
        ev.push(e.clone());
    });
    (r, ev)
}

/// The bed points the run measured, in order.
fn measured_points(ev: &[MeshEvent]) -> Vec<(f64, f64)> {
    ev.iter()
        .filter_map(|e| match e {
            MeshEvent::Point { bed, .. } => Some(*bed),
            _ => None,
        })
        .collect()
}

/// A part of the region (bean ksk-213c): only its grid is probed, at the
/// configured spacing; the switch probe's zero, outside that grid, is
/// read directly and is physical; outside the grid the clamped edge
/// values apply.
#[test]
fn switch_probe_sub_region_probes_only_its_grid() {
    let (cfg, o, m, sim) = trident_up("sub", trident_surface(), 0.0);
    // 70 x 60 mm at spacing 60: two cells by one, X shifted inside.
    let (r, ev) = calibrate_area(&m, ((40.0, 190.0), (110.0, 250.0)));
    let mesh = r.unwrap();
    println!("{}", mesh.dump());
    assert_eq!(
        (mesh.min, mesh.max, mesh.count),
        ((30.0, 190.0), (150.0, 250.0), (3, 2))
    );
    assert_eq!(
        measured_points(&ev),
        vec![
            (30.0, 190.0),
            (90.0, 190.0),
            (150.0, 190.0),
            (150.0, 250.0),
            (90.0, 250.0),
            (30.0, 250.0)
        ]
    );
    // Then the zero, at the homing point (150, 150), outside the grid.
    assert_eq!(ev.len(), 7);
    let MeshEvent::Reference { bed, .. } = ev[6] else {
        panic!("{:?}", ev[6]);
    };
    assert_eq!(bed, (150.0, 150.0));
    let us = 1.0 / spm(&cfg, Axis::Z);
    let err = shape_error(&mesh, &o);
    assert!(err <= 2.0 * us, "{err}");
    // Outside the grid: the clamped edge value (here the corner
    // (150, 190) for a point at X250 Y60).
    m.move_to([Some(250.0), Some(60.0), Some(0.2)], 100.0)
        .unwrap();
    let c = frame(&m, &cfg, &sim);
    let t = sim.toolhead();
    assert_eq!(mesh.at(250.0, 60.0), mesh.at(150.0, 190.0));
    assert!(
        (t[2] + c - (0.2 + mesh.at(150.0, 190.0))).abs() <= us + 1e-9,
        "{t:?} {c}"
    );
    // The zero is physical: the nozzle's gap at the grid points equals
    // the gap at the homing point without the mesh.
    let pts: Vec<(f64, f64)> = [(0, 0), (2, 0), (1, 1), (2, 1)]
        .iter()
        .map(|&(i, j)| mesh.point(i, j))
        .collect();
    let (w, _) = physical_zero(&m, &sim, &o, mesh.reference, &pts);
    assert!(w <= 3.0 * us, "{w}");
    m.shutdown().unwrap();
    sim.stop();
}

/// The same part measured as a sub-region and inside the whole mesh:
/// the same values at the same points (both zeroed at the homing point).
#[test]
fn sub_region_values_match_the_whole_mesh() {
    let (cfg, _o, m, sim) = trident_up("sub-match", trident_surface(), 0.0);
    let full = calibrate(&m).0.unwrap();
    m.move_to([None, None, Some(10.0)], 100.0).unwrap();
    let (r, ev) = calibrate_area(&m, ((215.0, 30.0), (265.0, 90.0)));
    let sub = r.unwrap();
    assert_eq!(
        (sub.min, sub.max, sub.count),
        ((210.0, 30.0), (270.0, 90.0), (2, 2))
    );
    assert_eq!(ev.len(), 5, "4 points and the zero");
    let us = 1.0 / spm(&cfg, Axis::Z);
    for j in 0..2 {
        for i in 0..2 {
            let (x, y) = sub.point(i, j);
            let d = sub.z[j * 2 + i] - full.at(x, y);
            // Grid points of both (spacing kept, aligned here).
            println!(
                "X{x} Y{y}: sub {:+.5} full {:+.5}",
                sub.z[j * 2 + i],
                full.at(x, y)
            );
            assert!(d.abs() <= 3.0 * us, "X{x} Y{y}: {d}");
        }
    }
    m.shutdown().unwrap();
    sim.stop();
}

#[test]
fn eddy_probe_sub_region() {
    let cfg = ender("eddy-sub", |t| t);
    let s = surface((117.5, 117.5), 117.5, 0.3, 0.1, 0.03);
    let o = so([30.0, 25.0, 12.0], s, 0.0);
    let (m, sim) = bring_up(&cfg, &o);
    m.home(&[]).unwrap();
    // 20..215 with 5 points: spacing 48.75; a 50 mm square is two cells.
    let (r, ev) = calibrate_area(&m, ((150.0, 150.0), (200.0, 200.0)));
    let mesh = r.unwrap();
    println!("{}", mesh.dump());
    assert_eq!(mesh.count, (3, 3));
    assert!((mesh.max.0 - mesh.min.0 - 97.5).abs() < 1e-9);
    assert!(mesh.max.0 <= 215.0 + 1e-9 && mesh.min.0 <= 150.0 && mesh.max.1 >= 200.0);
    assert_eq!(ev.len(), 10);
    assert!(matches!(ev[9], MeshEvent::Reference { .. }));
    let err = shape_error(&mesh, &o);
    assert!(err <= 0.01, "{err}");
    m.shutdown().unwrap();
    sim.stop();
}

/// A switch-probe homing point the probe cannot reach (outside the
/// configured region): the grid grows toward it to the region's edge
/// and the zero is interpolated (clamped) as for the whole region.
#[test]
fn unreachable_switch_zero_grows_the_grid() {
    let cfg = trident("sub-grow", |t| {
        t.replace(
            "        xy-position 150 150\n",
            "        xy-position 150 -50\n",
        )
    });
    let o = so([150.0, 150.0, 50.0], trident_surface(), 0.0);
    let (m, sim) = bring_up(&cfg, &o);
    m.home(&[]).unwrap();
    // The grid the G-code layer's note describes is the one probed.
    let planned = m.bed_mesh_region(((200.0, 200.0), (250.0, 250.0))).unwrap();
    let (r, ev) = calibrate_area(&m, ((200.0, 200.0), (250.0, 250.0)));
    let mesh = r.unwrap();
    assert_eq!(planned.count, mesh.count);
    assert_eq!((planned.min, planned.max), (mesh.min, mesh.max));
    assert_eq!((mesh.min.1, mesh.max.1, mesh.count.1), (30.0, 270.0, 5));
    // X grows too: from 150 (the homing point) to 250, two cells.
    assert_eq!(mesh.count.0, 3);
    assert!(ev.iter().all(|e| matches!(e, MeshEvent::Point { .. })));
    assert_eq!(ev.len(), 15);
    m.shutdown().unwrap();
    sim.stop();
}

#[test]
fn bad_area_is_refused() {
    let (_cfg, _o, m, sim) = trident_up("sub-bad", trident_surface(), 0.0);
    let (r, ev) = calibrate_area(&m, ((100.0, 100.0), (50.0, 150.0)));
    assert!(
        matches!(&r, Err(MachineError::Refused(s)) if s.contains("lower corner")),
        "{r:?}"
    );
    assert!(ev.is_empty() && m.bed_mesh().is_none());
    m.shutdown().unwrap();
    sim.stop();
}

/// A fine mesh (49 x 49 points, 5 mm cells) cuts every travel move into
/// many pieces that merge into almost no segments; the segment budget's
/// smooth class must not learn from them a count that then lets dense
/// arcs (0.1 mm chords at 32 microsteps) through faster than the device
/// queues hold: least queued motion at or above the 100 ms guarantee, at
/// both firmware queue depths.
#[test]
fn fine_mesh_pieces_do_not_let_dense_arcs_starve_the_queue() {
    for depth in [None, Some(64)] {
        let cfg = trident("fine-mesh", |t| t);
        let mut o = so([150.0, 150.0, 50.0], trident_surface(), 0.0);
        o.queue_depth = depth;
        let (m, _sim) = bring_up(&cfg, &o);
        m.home(&[]).unwrap();
        m.move_to([Some(150.0), Some(150.0), Some(0.3)], 50.0)
            .unwrap();
        let n = 49;
        let (lo, hi) = (30.0, 270.0);
        let h = (hi - lo) / (n - 1) as f64;
        let z: Vec<f64> = (0..n * n)
            .map(|k| {
                let (x, y) = (lo + h * (k % n) as f64, lo + h * (k / n) as f64);
                0.1 * (x / 20.0).sin() * (y / 25.0).cos()
            })
            .collect();
        let mesh = BedMesh::new(
            (lo, lo),
            (hi, hi),
            (n, n),
            z,
            (150.0, 150.0),
            (5.0, 10.0),
            0.005,
        )
        .unwrap();
        m.install_bed_mesh(mesh).unwrap();
        let before = m.motion_stats();
        for k in 0..4 {
            // Travel across the bed through many cells, then dense arcs.
            let f = f64::from(k);
            m.queue_move([Some(40.0 + 10.0 * f), Some(260.0), None], None, 300.0)
                .unwrap();
            m.queue_move([Some(250.0), Some(60.0 + 10.0 * f), None], None, 300.0)
                .unwrap();
            let (cx, cy, r) = (100.0 + 20.0 * f, 120.0, 3.0);
            m.queue_move([Some(cx + r), Some(cy), None], None, 300.0)
                .unwrap();
            let chords = (2.0 * std::f64::consts::PI * r / 0.1).ceil() as usize;
            for i in 1..=5 * chords {
                let a = 2.0 * std::f64::consts::PI * i as f64 / chords as f64;
                m.queue_move(
                    [Some(cx + r * a.cos()), Some(cy + r * a.sin()), None],
                    None,
                    200.0,
                )
                .unwrap();
            }
        }
        m.wait_idle().unwrap();
        let st = m.motion_stats();
        println!(
            "depth {depth:?}: {} moves, least queued {:?} ms",
            st.moves - before.moves,
            st.min_buffered
                .iter()
                .map(|b| (b * 1e4).round() / 10.0)
                .collect::<Vec<_>>()
        );
        for b in &st.min_buffered {
            assert!(*b >= 0.1, "depth {depth:?}: least queued {b} s");
        }
        m.shutdown().unwrap();
    }
}
