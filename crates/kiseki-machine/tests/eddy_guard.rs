// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The eddy travel guard, slice 1 (`docs/eddy-travel-guard-proposal.md`,
//! bean ksk-3mdo), in virtual time: the X/Y travel of a bed measurement
//! with the eddy probe stops before a bed that comes within the guard
//! height under the coil, on the simulated eddy Trident (CoreXY, coil on the
//! EBB36: the stop relayed by the host), the Ender 3 with the Eddy USB
//! (cartesian, relayed) and the Ender test fixture (coil on the SKR: local).
//! The crash check is the simulator's nozzle gap
//! (`SimPrinter::min_nozzle_gap`).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

mod common;
use common::*;
use kiseki_config::{Axis, PrinterConfig};
use kiseki_machine::sim::{BedSurface, SimOptions, SimPrinter};
use kiseki_machine::*;
use kiseki_sim::SimEddyProbeFault;
use std::time::Duration;

fn trident(test: &str) -> PrinterConfig {
    let text = std::fs::read_to_string(root().join("configs/sim/trident-eddy.kdl")).unwrap();
    let dir =
        std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("machine-guard-{test}"));
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("printer.kdl");
    std::fs::write(&f, text).unwrap();
    let mut o = opts();
    o.include_dirs.push(root().join("configs/sim"));
    kiseki_machine::sim::with_model_calibration(PrinterConfig::load(&f, &o).unwrap())
}

fn so(surface: BedSurface) -> SimOptions {
    SimOptions {
        bed_surface: surface,
        ..sim_opts([150.0, 150.0, 30.0])
    }
}

fn up(cfg: &PrinterConfig, so: &SimOptions) -> (Machine, SimPrinter) {
    let (m, sim) = bring_up(cfg, so);
    m.home(&[]).unwrap();
    (m, sim)
}

/// A planar tilt applied after homing: the bed rises by `slope` per mm
/// toward -`dir` from bed X/Y `zero` (the coil's homing point, where Z
/// homing measured it: the frame stays). `axis` 0: X, 1: Y. Returns the
/// rise (mm, + = higher than at the homing point) at a coordinate.
fn rise_toward_minus(
    sim: &SimPrinter,
    axis: usize,
    slope: f64,
    zero: f64,
) -> impl Fn(f64) -> f64 + use<> {
    // gap = c + b v: a smaller gap is a higher bed.
    let mut t = [0.0; 3];
    t[1 + axis] = slope;
    t[0] = -slope * zero;
    sim.set_bed_tilt(t);
    move |v| slope * (zero - v)
}

fn xy_motor_steps(cfg: &PrinterConfig, sim: &SimPrinter) -> Vec<i64> {
    sim.motor_steps()
        .into_iter()
        .zip(&cfg.steppers)
        .filter(|(_, s)| !s.role.moves(Axis::Z) && (s.role.moves(Axis::X) || s.role.moves(Axis::Y)))
        .map(|(v, _)| v)
        .collect()
}

/// Per motor: the host's position minus the simulator's physical one
/// (the frames differ by the homing references, a constant while no step
/// is lost).
fn frame(m: &Machine, sim: &SimPrinter) -> Vec<f64> {
    m.position()
        .motors
        .iter()
        .zip(sim.motor_mm())
        .map(|(h, p)| h.mm - p)
        .collect()
}

/// No step lost: every motor's host position still differs from the
/// physical one by what it did before (`frame`), within 1 nm (the
/// toolhead is the motors' forward kinematics, so it is exact too).
fn assert_position_kept(before: &[f64], m: &Machine, sim: &SimPrinter) {
    for (i, (a, b)) in before.iter().zip(frame(m, sim)).enumerate() {
        assert!((a - b).abs() < 1e-6, "motor {i}: {a} -> {b}");
    }
}

/// The Trident eddy fixture's numbers this file relies on.
const SCAN: f64 = 3.0;
const G: f64 = 1.0;
const OFFSET_Y: f64 = 20.0;
const V: f64 = 200.0;
/// The coil's homing point (`xy-position`).
const HOME_COIL: (f64, f64) = (150.0, 100.0);

/// A bed rising 3.5 % toward -Y (the nozzle leads: the coil is 20 mm
/// behind it), probing at Y0: without the guard the nozzle reaches the bed
/// (rise 3.5 mm at the nozzle, scan height 3). With it the travel stops when
/// the coil reads 1 mm: nozzle clearance at least `g - slope (|offset| + v
/// 11 ms) - 0.05`; the machine Ready, X/Y no longer homed (stopped at
/// 200 mm/s > 50), Z homed and lifted, the message names the point, the
/// coil X/Y at the trigger, g and the reading at the stop.
#[test]
fn bed_beyond_scan_height_stops_the_travel() {
    let cfg = trident("beyond");
    assert_eq!(cfg.probing.speed, V);
    assert_eq!(cfg.probe_xy_offset(), (0.0, OFFSET_Y));
    let (m, sim) = up(&cfg, &so(BedSurface::default()));
    let slope = 0.035;
    let kept = frame(&m, &sim);
    let rise = rise_toward_minus(&sim, 1, slope, HOME_COIL.1);
    // Without the guard: the nozzle at the target is below the bed.
    assert!(SCAN - rise(0.0) < 0.0);
    sim.reset_min_nozzle_gap();
    let e = m.probe_point(150.0, 0.0).unwrap_err();
    let s = e.to_string();
    println!("{s}");
    let low = sim.min_nozzle_gap();
    let gs = m.guard_stop().unwrap();
    println!("{gs:?}\nlowest nozzle gap {low:.3}");
    let bound = G - slope * (OFFSET_Y + V * 0.011) - 0.05;
    assert!(
        low > 0.0 && low >= bound,
        "nozzle down to {low:.3}, bound {bound:.3}"
    );
    assert!(matches!(e, MachineError::Probe(_)), "{e:?}");
    assert_eq!(m.state(), State::Ready);
    assert_eq!(m.homed(), [false, false, true]);
    assert!(!gs.xy_homed && gs.stop_speed > KEEP_HOMED_SPEED, "{gs:?}");
    // Up by scan-height - g + 1 from the travel Z (both on Z microsteps).
    assert_lifted(&cfg, &gs);
    assert!((sim.toolhead()[2] - 6.0).abs() < 0.01);
    assert!(
        s.starts_with("probing at X150 Y0 (eddy probe at X150 Y20): "),
        "{s}"
    );
    assert!(s.contains("travel stopped by the eddy travel guard"), "{s}");
    assert!(s.contains("within 1.00 mm"), "{s}");
    assert!(
        s.contains(
            &format!("under the coil at X150 Y{:.1}", gs.trigger_coil.1).replace(".0 ", " ")
        ),
        "{s}"
    );
    assert!(s.contains("2.00 mm higher than at the homing point"), "{s}");
    assert!(s.contains("ms after the trigger), reading "), "{s}");
    assert!(s.contains("Z lifted to 6"), "{s}");
    assert!(s.contains("Level the bed by hand first"), "{s}");
    assert!(
        s.contains("X and Y stopped abruptly") && s.contains("home X Y"),
        "{s}"
    );
    assert_position_kept(&kept, &m, &sim);
    // Home X/Y and the machine goes on.
    m.home(&[Axis::X, Axis::Y]).unwrap();
    assert_eq!(m.homed(), [true, true, true]);
    drop(m);
    sim.stop();
}

/// The Ender 3 with the Eddy USB (cartesian, the coil on the RP2040: the
/// stop relayed by the host) at its 50 mm/s probing speed: the guard stops
/// before the raised side, X/Y stay homed (50 mm/s is the keep-homed
/// speed), the toolhead is the motors' forward kinematics, and homing X
/// afterwards finds the endstop at the same microstep (position kept).
#[test]
fn ender_guard_stop_keeps_xy_homed() {
    let cfg = config("ender3-skr-mini-eddy.kdl");
    assert_eq!(cfg.probing.speed, 50.0);
    let off = cfg.probe_xy_offset();
    let home = cfg.axis(Axis::Z).homing.clone().unwrap().xy.unwrap();
    let (m, sim) = bring_up(&cfg, &sim_opts([100.0, 100.0, 30.0]));
    m.home(&[]).unwrap();
    let kept = frame(&m, &sim);
    // Rising toward -X from the coil's homing point (the coil leads: its
    // offset is -40 in X), 2.5 %: the coil at X10 would be 2.7 mm higher.
    let rise = rise_toward_minus(&sim, 0, 0.025, home.0);
    let target = (50.0, home.1 - off.1);
    assert!(rise(target.0 + off.0) > cfg.probing.height.z());
    sim.reset_min_nozzle_gap();
    let e = m.probe_point(target.0, target.1).unwrap_err();
    let s = e.to_string();
    let gs = m.guard_stop().unwrap();
    println!("{s}\n{gs:?}\nlowest nozzle gap {:.3}", sim.min_nozzle_gap());
    assert!(s.contains("travel stopped by the eddy travel guard"), "{s}");
    assert!(!s.contains("no longer homed"), "{s}");
    assert!(sim.min_nozzle_gap() > 0.5);
    assert!(
        gs.stop_speed <= KEEP_HOMED_SPEED + 1e-9 && gs.stop_speed > 40.0,
        "{gs:?}"
    );
    assert!(gs.xy_homed);
    assert_eq!(m.homed(), [true, true, true]);
    assert_eq!(m.state(), State::Ready);
    // The bed under the coil at the trigger was g closer than the travel.
    let g = guard_height(cfg.probing.height.z(), 1.0);
    assert_eq!(gs.guard_height, g);
    assert!(
        (rise(gs.trigger_coil.0) - (cfg.probing.height.z() - g)).abs() < 0.05,
        "{gs:?}"
    );
    assert_position_kept(&kept, &m, &sim);
    // A G1 to a known point, then G28 X: the endstop at the same
    // microstep as the first homing found it.
    m.move_to([Some(100.0), Some(100.0), None], 50.0).unwrap();
    let r = m.home(&[Axis::X]).unwrap();
    let us = 1.0 / spm(&cfg, Axis::X);
    println!("X re-homed: correction {:.5} mm", r[0].correction);
    assert!(r[0].correction.abs() <= us + 1e-9, "{r:?}");
    drop(m);
    sim.stop();
}

/// The Ender test fixture (coil on the SKR with the motors: a local stop,
/// no relay): the device stops the motors on the motion tick after the
/// trigger sample. At 100 mm/s the travelling axis (X: the only motor in
/// the group) is no longer homed, Y stays homed, and the host still knows
/// where the motors are.
#[test]
fn local_guard_stop() {
    let cfg = config("ender3-skr-mini-test-fixture.kdl");
    assert_eq!(cfg.probe_xy_offset(), (0.0, 0.0));
    let home = cfg.axis(Axis::Z).homing.clone().unwrap().xy.unwrap();
    let (m, sim) = bring_up(&cfg, &sim_opts([30.0, 25.0, 12.0]));
    m.home(&[]).unwrap();
    let kept = frame(&m, &sim);
    // Rising toward +X: the bed 1.75 mm higher at X205 (rise of g 0.75 below
    // the scan height 2.5).
    let slope = -0.02;
    let rise = rise_toward_minus(&sim, 0, slope, home.0);
    let e = m.probe_point(230.0, home.1).unwrap_err();
    let gs = m.guard_stop().unwrap();
    println!("{e}\n{gs:?}");
    assert!(guard_stopped_msg(&e));
    // The trigger tick is the sample's stamp, the middle of its conversion:
    // the stop follows half a conversion, the chip read and a motion tick
    // later (the relayed stops of the other tests add the relay).
    let lat = gs.stop_latency.unwrap();
    let half = cfg.eddy_probe.as_ref().unwrap().conversion_s() / 2.0;
    assert!(
        lat > half && lat < half + 1e-3,
        "stop latency {lat}, half a conversion {half}"
    );
    assert!(gs.stop_speed > KEEP_HOMED_SPEED);
    assert_eq!(m.homed(), [false, true, true]);
    assert!(
        s_has(&e, "X stopped abruptly") && s_has(&e, "home X."),
        "{e}"
    );
    assert!(
        (rise(gs.trigger_coil.0) - (2.5 - 0.75)).abs() < 0.05,
        "{gs:?}"
    );
    // The stop path: the latency at 100 mm/s (plus a tick).
    let past = gs.stop_nozzle.0 - gs.trigger_nozzle.0;
    assert!(past >= 0.0 && past <= 100.0 * (lat + 2e-4), "{gs:?}");
    assert_position_kept(&kept, &m, &sim);
    drop(m);
    sim.stop();
}

fn assert_lifted(cfg: &PrinterConfig, gs: &GuardStop) {
    let z = gs.z_lifted_to.unwrap();
    let want = SCAN + SCAN - G + GUARD_LIFT_MARGIN;
    assert!((z - want).abs() <= 1.0 / spm(cfg, Axis::Z), "{gs:?}");
}

fn guard_stopped_msg(e: &MachineError) -> bool {
    matches!(e, MachineError::Probe(s) if s.contains("travel stopped by the eddy travel guard"))
}

fn s_has(e: &MachineError, what: &str) -> bool {
    e.to_string().contains(what)
}

/// The bed rising 2 % toward -X from the coil's homing point: `probe.at`,
/// the bed mesh and Z tilt each stop on their first travel; the mesh says
/// "no mesh applied", Z tilt "nothing was corrected". After a correction
/// (the bed knocked between rounds) Z tilt takes the undo path with the
/// pivot hint, as for a reading outside the window.
#[test]
fn z_tilt_mesh_probe_at_are_guarded() {
    let cfg = trident("procs");
    let (m, sim) = up(&cfg, &so(BedSurface::default()));
    let _ = rise_toward_minus(&sim, 0, 0.02, HOME_COIL.0);
    let e = m.probe_point(10.0, 80.0).unwrap_err();
    println!("probe.at: {e}");
    assert!(guard_stopped_msg(&e), "{e}");
    m.home(&[Axis::X, Axis::Y]).unwrap();
    let e = m.bed_mesh_calibrate(&mut |_| {}).unwrap_err();
    println!("mesh: {e}");
    assert!(s_has(&e, "travel stopped by the eddy travel guard"), "{e}");
    assert!(s_has(&e, "no mesh applied"), "{e}");
    assert!(m.guard_stop().is_some());
    m.home(&[Axis::X, Axis::Y]).unwrap();
    let e = m.z_tilt_adjust(&mut |_| {}).unwrap_err();
    println!("z-tilt: {e}");
    assert!(s_has(&e, "travel stopped by the eddy travel guard"), "{e}");
    assert!(s_has(&e, "nothing was corrected, Z stays homed"), "{e}");
    assert_eq!(m.state(), State::Ready);
    drop(m);
    sim.stop();
    // After a correction: round 1 measures a tilted bed and corrects it;
    // then the bed rises 2.8 mm toward X10 (where round 2 starts).
    let tilt = [0.0, 0.0025, -0.002];
    let (m, sim) = up(
        &cfg,
        &SimOptions {
            bed_tilt: tilt,
            ..so(BedSurface::default())
        },
    );
    let mut corrected = 0;
    let r = m.z_tilt_adjust(&mut |e| {
        if matches!(e, ZTiltEvent::Corrected { round: 1, .. }) {
            corrected += 1;
            sim.set_bed_tilt([tilt[0] - 2.9, tilt[1] + 0.01, tilt[2]]);
        }
    });
    let s = r.unwrap_err().to_string();
    println!("z-tilt after a correction: {s}");
    assert_eq!(corrected, 1);
    assert!(s.contains("travel stopped by the eddy travel guard"), "{s}");
    assert!(s.contains("pivots are mis-declared"), "{s}");
    assert!(
        s.contains("every correction of this run was undone") && s.contains("Z stays homed"),
        "{s}"
    );
    assert_eq!(m.state(), State::Ready);
    assert!(m.homed()[2]);
    drop(m);
    sim.stop();
}

/// A normal bed (bowl, twist and bumps within `max-range`, the coil's
/// noise on): Z tilt and the full 5x5 mesh at 200 mm/s run with no guard
/// stop, and the mesh matches the bed.
#[test]
fn no_false_stop_on_a_normal_bed() {
    let cfg = trident("normal");
    let surface = BedSurface {
        centre: (150.0, 150.0),
        radius: 150.0,
        bowl: 0.25,
        twist: 0.15,
        bumps: 0.06,
        bump_count: 8,
        bump_width: 25.0,
        bump_seed: 7,
    };
    let (m, sim) = up(&cfg, &so(surface));
    sim.reset_min_nozzle_gap();
    let r = m.z_tilt_adjust(&mut |_| {}).unwrap();
    println!("z-tilt: {:?}", r.spreads);
    assert!(m.guard_stop().is_none());
    let mesh = m.bed_mesh_calibrate(&mut |_| {}).unwrap();
    assert!(m.guard_stop().is_none());
    assert_eq!(m.homed(), [true, true, true]);
    // The mesh against the bed at its grid points (bed X/Y, where the
    // coil measured): differences from the first point, so no assumption
    // about the mesh's zero. The mesh is cleared first so the measuring
    // moves keep the motors' Z.
    let mesh_was = mesh.clone();
    m.bed_mesh_clear().unwrap();
    let mesh = mesh_was;
    let bed = |x: f64, y: f64| -sim_gap_at(&m, &sim, x, y);
    let p0 = mesh.point(0, 0);
    let (m0, b0) = (mesh.at(p0.0, p0.1), bed(p0.0, p0.1));
    let mut worst = 0.0f64;
    for j in 0..mesh.count.1 {
        for i in 0..mesh.count.0 {
            let (x, y) = mesh.point(i, j);
            worst = worst.max(((mesh.at(x, y) - m0) - (bed(x, y) - b0)).abs());
        }
    }
    println!(
        "mesh vs bed: worst {worst:.4} mm; lowest nozzle gap {:.3}",
        sim.min_nozzle_gap()
    );
    assert!(worst < 0.01, "{worst}");
    drop(m);
    sim.stop();
}

/// The physical gap under the coil with the coil at bed X/Y (x, y) and the
/// nozzle at the scan height: the simulator's own bed, read by moving
/// there (a plain move: the test's measuring stick).
fn sim_gap_at(m: &Machine, sim: &SimPrinter, x: f64, y: f64) -> f64 {
    m.move_to([Some(x), Some(y - OFFSET_Y), Some(SCAN)], 100.0)
        .unwrap();
    sim.bed_gap().unwrap() - SCAN
}

/// Probe at a far point; once the toolhead is moving fast toward it, run
/// `act`. Returns the result and the toolhead Y when `act` ran.
fn probe_and_act(
    m: &Machine,
    sim: &SimPrinter,
    to: (f64, f64),
    act: &(dyn Fn() + Sync),
) -> (Result<PointProbe, MachineError>, f64) {
    std::thread::scope(|s| {
        let h = m
            .clock()
            .spawn_scoped(s, "probe", || m.probe_point(to.0, to.1))
            .unwrap();
        let mut y = f64::NAN;
        for _ in 0..5000 {
            let t = sim.toolhead();
            if t[1] > 140.0 {
                y = t[1];
                break;
            }
            m.clock().sleep(Duration::from_millis(1));
        }
        assert!(y.is_finite(), "never moving");
        act();
        (h.join().unwrap(), y)
    })
}

/// An erroring or stale coil stream during a guarded travel: the device
/// stops the motors and latches its fault; the machine faults (as in eddy Z
/// homing), within the stale bound plus the relay at 200 mm/s.
#[test]
fn stream_error_or_stale_mid_travel_faults() {
    for fault in [
        SimEddyProbeFault::Bus,
        SimEddyProbeFault::Amplitude,
        SimEddyProbeFault::Silent,
    ] {
        let cfg = trident("stream");
        let (m, sim) = up(&cfg, &so(BedSurface::default()));
        let p = sim.eddy_probe().unwrap();
        let (r, y_at) = probe_and_act(&m, &sim, (150.0, 280.0), &|| {
            p.lock().unwrap().fault = fault;
        });
        let y_stop = sim.toolhead()[1];
        let e = r.unwrap_err();
        println!("{fault:?}: injected at Y{y_at:.2}, stopped at Y{y_stop:.2}: {e}");
        assert!(matches!(e, MachineError::Faulted(_)), "{e:?}");
        assert!(matches!(m.state(), State::Faulted(_)));
        // Stale bound 26 ms + a conversion + the relay at 200 mm/s: about
        // 7 mm; nowhere near the end of the travel.
        assert!(
            y_stop - y_at < 8.0,
            "{fault:?}: kept moving {:.2} mm",
            y_stop - y_at
        );
        assert!(y_stop < 270.0);
        let a = sim.motor_steps();
        m.clock().sleep(Duration::from_millis(200));
        assert_eq!(a, sim.motor_steps(), "still moving");
        p.lock().unwrap().fault = SimEddyProbeFault::None;
        drop(m);
        sim.stop();
    }
}

/// The probe's device (the EBB36) lost mid travel: the Manta stops X/Y on
/// its keepalive (50 ms: at most 10 mm at 200 mm/s), the machine faults.
#[test]
fn probe_device_lost_mid_travel() {
    let cfg = trident("lost");
    let tool = cfg.devices.iter().position(|d| d.name == "tool").unwrap();
    assert_eq!(cfg.eddy_probe.as_ref().unwrap().device, tool);
    let (m, sim) = up(&cfg, &so(BedSurface::default()));
    let (r, y_at) = probe_and_act(&m, &sim, (150.0, 280.0), &|| sim.device(tool).mute(true));
    let y_stop = sim.toolhead()[1];
    let e = r.unwrap_err();
    println!("muted at Y{y_at:.2}, stopped at Y{y_stop:.2}: {e}");
    assert!(matches!(e, MachineError::Faulted(_)), "{e:?}");
    assert!(y_stop - y_at < 12.0, "kept moving {:.2} mm", y_stop - y_at);
    let a = sim.motor_steps();
    m.clock().sleep(Duration::from_millis(200));
    assert_eq!(a, sim.motor_steps(), "still moving");
    sim.device(tool).mute(false);
    drop(m);
    sim.stop();
}

/// The bed already within the guard height under the coil when the
/// travel is armed: refused, no X/Y motor step, X/Y stay homed, Z lifted.
#[test]
fn already_close_at_the_start_is_refused() {
    let cfg = trident("start");
    let (m, sim) = up(&cfg, &so(BedSurface::default()));
    // The whole bed 2.5 mm higher: the coil reads 0.5 mm at the scan height.
    sim.set_bed_tilt([-2.5, 0.0, 0.0]);
    let before = xy_motor_steps(&cfg, &sim);
    let e = m.probe_point(150.0, 240.0).unwrap_err();
    let gs = m.guard_stop().unwrap();
    println!("{e}\n{gs:?}");
    assert!(s_has(&e, "the bed was already within 1.00 mm"), "{e}");
    assert!(s_has(&e, "nothing moved in X/Y"), "{e}");
    assert_eq!(xy_motor_steps(&cfg, &sim), before, "X/Y moved");
    assert!(gs.at_start && gs.xy_homed && gs.stop_speed == 0.0, "{gs:?}");
    assert!(
        matches!(gs.reading, GuardReading::Height(h) if (h - 0.5).abs() < 0.02),
        "{gs:?}"
    );
    assert_eq!(m.homed(), [true, true, true]);
    assert_eq!(m.state(), State::Ready);
    assert_lifted(&cfg, &gs);
    drop(m);
    sim.stop();
}

/// The record ksk-dscn reads: the trigger X/Y of nozzle and coil (the
/// coil = nozzle + offset), the bed height there (scan height - g, as the
/// simulator's bed has it), the stop X/Y (where the motors are, past the
/// trigger along the travel by the stop path), the reading at the stop
/// (the simulator's bed there).
#[test]
fn guard_stop_record_for_dscn() {
    let cfg = trident("record");
    let (m, sim) = up(&cfg, &so(BedSurface::default()));
    let slope = 0.02;
    let rise = rise_toward_minus(&sim, 1, slope, HOME_COIL.1);
    let _ = m.probe_point(150.0, -40.0).unwrap_err();
    let gs = m.guard_stop().unwrap();
    println!("{gs:?}");
    assert_eq!(gs.target, (150.0, -40.0));
    assert_eq!(gs.guard_height, G);
    assert!(!gs.at_start);
    assert_eq!(
        gs.trigger_coil,
        (gs.trigger_nozzle.0, gs.trigger_nozzle.1 + OFFSET_Y)
    );
    assert_eq!(
        gs.stop_coil,
        (gs.stop_nozzle.0, gs.stop_nozzle.1 + OFFSET_Y)
    );
    // The travel Z (on a Z microstep) minus g.
    assert!(
        (gs.bed_height - (SCAN - G)).abs() <= 1.0 / spm(&cfg, Axis::Z),
        "{gs:?}"
    );
    // The simulator's bed at the trigger's coil X/Y: g below the scan
    // height within a conversion's averaging.
    assert!(
        (rise(gs.trigger_coil.1) - gs.bed_height).abs() < 0.05,
        "{gs:?}"
    );
    // Stopped past the trigger, by at most the stop path at 200 mm/s.
    let past = gs.trigger_nozzle.1 - gs.stop_nozzle.1;
    println!("stop path {past:.3} mm, latency {:?}", gs.stop_latency);
    assert!((0.0..V * 0.011).contains(&past), "{past}");
    let lat = gs.stop_latency.unwrap();
    assert!(lat > 0.0 && lat < 0.011, "{lat}");
    let phys = sim.toolhead();
    assert!((phys[1] - gs.stop_nozzle.1).abs() < 0.01 && phys[0] == gs.stop_nozzle.0);
    let GuardReading::Height(h) = gs.reading else {
        panic!("{gs:?}")
    };
    let want = SCAN - rise(gs.stop_coil.1);
    assert!((h - want).abs() < 0.02, "reading {h}, bed {want}");
    assert!(h < G);
    drop(m);
    sim.stop();
}

/// What a guarded travel costs over a plain move in virtual time: a probe
/// at the current point (readings only), the same travel as a plain move,
/// and the probe with the travel. Printed for the report; bounded.
#[test]
fn guarded_travel_cost() {
    let cfg = trident("cost");
    let (m, sim) = up(&cfg, &so(BedSurface::default()));
    let clk = m.clock();
    let a = (150.0, 80.0);
    let b = (150.0, 240.0);
    m.probe_point(a.0, a.1).unwrap();
    let t = clk.now();
    m.probe_point(a.0, a.1).unwrap();
    let readings = clk.elapsed(t);
    let t = clk.now();
    m.move_to([Some(b.0), Some(b.1), None], V).unwrap();
    m.move_to([Some(a.0), Some(a.1), None], V).unwrap();
    let plain = clk.elapsed(t) / 2;
    let t = clk.now();
    m.probe_point(b.0, b.1).unwrap();
    let guarded = clk.elapsed(t);
    let extra = guarded.saturating_sub(readings + plain);
    println!(
        "readings {readings:?}, plain travel {plain:?}, guarded probe {guarded:?}: guard costs {extra:?} per travel"
    );
    assert!(m.guard_stop().is_none());
    assert!(extra < Duration::from_millis(400), "{extra:?}");
    drop(m);
    sim.stop();
}

/// Far readings (amplitude-high: off the sheet, a hole) during the travel
/// are not a stop: the travel reaches the point, and the stationary
/// reading there refuses ("reads far"), the machine Ready, X/Y homed.
#[test]
fn far_readings_during_the_travel_are_ignored() {
    let cfg = trident("far");
    let (m, sim) = up(&cfg, &so(BedSurface::default()));
    sim.eddy_probe().unwrap().lock().unwrap().fault = SimEddyProbeFault::Far;
    let e = m.probe_point(150.0, 240.0).unwrap_err();
    println!("{e}");
    assert!(s_has(&e, "reads far") && !guard_stopped_msg(&e), "{e}");
    assert!(m.guard_stop().is_none());
    let t = sim.toolhead();
    assert!(
        (t[0] - 150.0).abs() < 0.01 && (t[1] - 240.0).abs() < 0.01,
        "{t:?}"
    );
    assert_eq!(m.homed(), [true, true, true]);
    assert_eq!(m.state(), State::Ready);
    sim.eddy_probe().unwrap().lock().unwrap().fault = SimEddyProbeFault::None;
    drop(m);
    sim.stop();
}

/// The Ender's Eddy USB coil sits 40 mm to -X of the nozzle, so travelling
/// toward +X the NOZZLE leads by `L` = 40 mm. When the coil reads `g` the
/// bed under the nozzle is `slope x L` closer, plus `slope x` the stop path
/// after the trigger: the guard keeps the nozzle off a planar bed for
/// slopes below `g / (L + stop path)` (0.75 / 40.2 = 1.87 % at 50 mm/s in
/// the simulator; `docs/eddy-travel-guard-proposal.md` "Coverage by
/// direction"). The bed is knocked after homing (pivoting about X60, so the
/// guard can trigger inside the X range): at 1.75 % the guard stops with
/// the nozzle 0.04 mm above the bed (within 0.02 of `g - slope (L + stop
/// path)`); at 2.0 %, past the limit, the nozzle reaches the bed before the
/// coil sees `g` (a known limit: see the next test).
#[test]
fn ender_nozzle_leading_covered_slope_is_g_over_the_lead() {
    for (slope, covered) in [(0.0175, true), (0.02, false)] {
        let cfg = config("ender3-skr-mini-eddy.kdl");
        let off = cfg.probe_xy_offset();
        assert_eq!(off.0, -40.0);
        let home = cfg.axis(Axis::Z).homing.clone().unwrap().xy.unwrap();
        let scan = cfg.probing.height.z();
        let g = guard_height(scan, 1.0);
        let (m, sim) = bring_up(&cfg, &sim_opts([100.0, 100.0, 30.0]));
        m.home(&[]).unwrap();
        // Rising toward +X, zero at X60 (bed X).
        let rise = rise_toward_minus(&sim, 0, -slope, 60.0);
        sim.reset_min_nozzle_gap();
        let e = m.probe_point(230.0, home.1 - off.1).unwrap_err();
        let low = sim.min_nozzle_gap();
        let gs = m.guard_stop().unwrap();
        println!("slope {slope}: {e}\n{gs:?}\nlowest nozzle gap {low:.3}");
        assert!(guard_stopped_msg(&e), "{e}");
        assert!(
            (rise(gs.trigger_coil.0) - (scan - g)).abs() < 0.05,
            "{gs:?}"
        );
        let path = gs.stop_nozzle.0 - gs.trigger_nozzle.0;
        let predicted = g - slope * (-off.0 + path);
        println!("predicted {predicted:.3}");
        if covered {
            assert!(low > 0.0, "nozzle down to {low:.3}");
            assert!((low - predicted).abs() < 0.02, "{low:.3} vs {predicted:.3}");
        } else {
            assert!(low < 0.0, "nozzle stayed {low:.3} above the bed");
        }
        assert_eq!(m.state(), State::Ready);
        drop(m);
        sim.stop();
    }
}

/// KNOWN LIMIT of slice 1 (review finding 1; the remedy is the user's
/// decision, `docs/handoff/ksk-3mdo.md` "Choices for the user"): on the
/// Ender with the bed tilted before Z homing (so the bed is at Z 0 under
/// the coil's homing point, X117.5), travelling toward +X with the nozzle
/// leading the guard never stops the nozzle before the bed. A trigger needs
/// the bed `scan - g` = 1.75 mm higher under the coil, and the coil reaches
/// only X195: slope >= 1.75 / 77.5 = 2.26 %; the nozzle meets the bed first
/// above `g / L` = 1.875 %. This test pins today's behaviour so that a
/// remedy has to change it:
/// - 2.2 %, probing at X235: no guard stop at all; the nozzle goes 0.085 mm
///   into the bed and the measurement succeeds;
/// - 2.6 %, probing at X230: a guard stop, but the nozzle was already
///   0.3 mm into the bed; X/Y reported homed (stopped at 50 mm/s: the
///   simulator loses no step in a collision, and the host cannot see one).
#[test]
fn known_limit_ender_nozzle_leading_meets_the_bed() {
    for (slope, x, stops) in [(0.022, 235.0, false), (0.026, 230.0, true)] {
        let cfg = config("ender3-skr-mini-eddy.kdl");
        let off = cfg.probe_xy_offset();
        let home = cfg.axis(Axis::Z).homing.clone().unwrap().xy.unwrap();
        let (m, sim) = bring_up(&cfg, &sim_opts([100.0, 100.0, 30.0]));
        m.home(&[]).unwrap();
        let _ = rise_toward_minus(&sim, 0, -slope, home.0);
        sim.reset_min_nozzle_gap();
        let r = m.probe_point(x, home.1 - off.1);
        let low = sim.min_nozzle_gap();
        println!(
            "slope {slope} to X{x}: {r:?}\n{:?}\nlowest nozzle gap {low:.3}",
            m.guard_stop()
        );
        assert!(low < 0.0, "the nozzle stayed {low:.3} above the bed");
        if stops {
            let e = r.unwrap_err();
            assert!(guard_stopped_msg(&e), "{e}");
            let gs = m.guard_stop().unwrap();
            assert!(gs.xy_homed);
            assert_eq!(m.homed(), [true, true, true]);
        } else {
            // The measurement succeeds: the coil at X195 reads the bed
            // inside the window, 0.8 mm under the coil.
            assert!(m.guard_stop().is_none());
            assert!(r.is_ok(), "{r:?}");
        }
        assert_eq!(m.state(), State::Ready);
        drop(m);
        sim.stop();
    }
}

/// A coil already erroring (Bus, Amplitude) when a probe starts: the
/// device refuses to arm the guard's trigger (its latest sample is an
/// error), a refusal with nothing moved in X/Y; the machine Ready and
/// homed. What
/// decides it is the latest coil sample the device holds when the arm
/// request arrives: here the fault has been on for 100 ms (25 samples).
/// A coil whose first erroring sample reaches the device after the arm is
/// a failure during the travel (`stream_error_or_stale_mid_travel_faults`).
#[test]
fn coil_already_erroring_when_a_probe_starts_is_refused() {
    for fault in [SimEddyProbeFault::Bus, SimEddyProbeFault::Amplitude] {
        let cfg = trident("before");
        let (m, sim) = up(&cfg, &so(BedSurface::default()));
        let p = sim.eddy_probe().unwrap();
        p.lock().unwrap().fault = fault;
        m.clock().sleep(Duration::from_millis(100));
        let before = xy_motor_steps(&cfg, &sim);
        let e = m.probe_point(150.0, 240.0).unwrap_err();
        println!("{fault:?}: {e}");
        assert!(matches!(e, MachineError::Probe(_)), "{e:?}");
        assert!(
            s_has(&e, "refused to arm") && s_has(&e, "nothing moved"),
            "{e}"
        );
        // Z went to the scan height first (unguarded until slice 2).
        assert_eq!(xy_motor_steps(&cfg, &sim), before, "{fault:?}: X/Y moved");
        assert_eq!(m.state(), State::Ready);
        assert_eq!(m.homed(), [true, true, true]);
        assert!(m.guard_stop().is_none());
        p.lock().unwrap().fault = SimEddyProbeFault::None;
        drop(m);
        sim.stop();
    }
}

/// The same before a Z tilt pass, with and without a correction before it:
/// the pass is refused at its first travel's arm, Z tilt's sensor-error
/// path (nothing corrected, or every correction undone; no pivot hint), the
/// machine Ready and homed.
#[test]
fn coil_already_erroring_before_a_z_tilt_pass_is_refused() {
    let tilt = [0.0, 0.0025, -0.002];
    for fault in [SimEddyProbeFault::Bus, SimEddyProbeFault::Amplitude] {
        for after_correction in [false, true] {
            let cfg = trident("before-zt");
            let (m, sim) = up(
                &cfg,
                &SimOptions {
                    bed_tilt: tilt,
                    ..so(BedSurface::default())
                },
            );
            let p = sim.eddy_probe().unwrap();
            let set = || {
                p.lock().unwrap().fault = fault;
                m.clock().sleep(Duration::from_millis(100));
            };
            if !after_correction {
                set();
            }
            let mut corrected = 0;
            let r = m.z_tilt_adjust(&mut |e| {
                if after_correction && matches!(e, ZTiltEvent::Corrected { round: 1, .. }) {
                    corrected += 1;
                    set();
                }
            });
            let e = r.unwrap_err();
            let s = e.to_string();
            println!("{fault:?} after correction {after_correction}: {s}");
            assert!(matches!(e, MachineError::ZTilt(_)), "{e:?}");
            assert!(s.contains("refused to arm"), "{s}");
            assert!(!s.contains("pivots"), "{s}");
            if after_correction {
                assert_eq!(corrected, 1);
                assert!(s.contains("every correction of this run was undone"), "{s}");
            } else {
                assert!(s.contains("nothing was corrected, Z stays homed"), "{s}");
            }
            assert_eq!(m.state(), State::Ready);
            assert_eq!(m.homed(), [true, true, true]);
            p.lock().unwrap().fault = SimEddyProbeFault::None;
            drop(m);
            sim.stop();
        }
    }
}
