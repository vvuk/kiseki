// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The eddy travel guard, slices 1 and 2 (beans ksk-3mdo and ksk-hmok), in virtual
//! time: the X/Y travel of a bed measurement, its Z descent to the scan height and eddy Z homing's move to
//! the Z `xy-position` (also Z tilt's travel back to it) stop before a bed
//! that comes within the guard height under the coil, on the simulated eddy
//! Trident (CoreXY, coil on the EBB36: the stop relayed by the host), the
//! Ender 3 with the Eddy USB (cartesian, relayed) and the Ender test fixture
//! (coil on the SKR: local). The crash check is the simulator's nozzle gap
//! (`SimPrinter::min_nozzle_gap`).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common;
use common::*;
use kiseki_config::probing::GuardNeed;
use kiseki_config::{Axis, PrinterConfig};
use kiseki_machine::sim::{BedSurface, SimOptions, SimPrinter};
use kiseki_machine::*;
use kiseki_sim::SimEddyProbeFault;
use std::time::Duration;

fn trident(test: &str) -> PrinterConfig {
    trident_with(test, "")
}

/// The Trident eddy fixture with `extra` added to its `probing` node.
fn trident_with(test: &str, extra: &str) -> PrinterConfig {
    let text = std::fs::read_to_string(root().join("configs/sim/trident-eddy.kdl"))
        .unwrap()
        .replace(
            "    scan-height 3 ",
            &format!("    {extra}\n    scan-height 3 "),
        );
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

/// A coordinate as the messages print it: at most three decimals, no
/// trailing zeros.
fn mm3(v: f64) -> String {
    let s = format!("{v:.3}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn xy_motor_steps(cfg: &PrinterConfig, sim: &SimPrinter) -> Vec<i64> {
    sim.motor_steps()
        .into_iter()
        .zip(&cfg.steppers)
        .filter(|(_, s)| {
            !crate::common::role_moves(s.drives, Axis::Z)
                && (crate::common::role_moves(s.drives, Axis::X)
                    || crate::common::role_moves(s.drives, Axis::Y))
        })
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
        s.contains(&format!(
            "under the coil at X150 Y{} ",
            mm3(gs.trigger_coil.1)
        )),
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
    let g = ender_g(&cfg);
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

/// An example printer with `extra` added to its `probing` node.
fn printer_with(test: &str, name: &str, extra: &str) -> PrinterConfig {
    let text = std::fs::read_to_string(root().join("configs/printers").join(name))
        .unwrap()
        .replace(
            "    scan-height 2.5 ",
            &format!("    {extra}\n    scan-height 2.5 "),
        );
    assert!(text.contains(extra));
    config_text(test, &text)
}

/// The Ender's guard height of an X/Y travel at its probing speed, depth
/// 1 (the same in every direction): from the config.
fn ender_g(cfg: &PrinterConfig) -> f64 {
    let off = cfg.probe_xy_offset();
    cfg.probing
        .guard
        .height_for(
            cfg.probing.height.z(),
            1.0,
            GuardNeed::xy_travel(
                off,
                cfg.probing.speed,
                kiseki_config::probing::GUARD_LATENCY_S
                    + cfg.eddy_probe.as_ref().unwrap().extra_trigger_s(),
            ),
        )
        .unwrap()
}

/// [`ender_g`] with the defaults: 2.5 % x (|(-40, -10)| + 50 x 11 ms) +
/// 0.1.
const ENDER_G: f64 = 0.025 * (41.231_056_256_176_6 + 0.55) + 0.1;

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
/// noise on): Z tilt (with its travel back to the homing point), the full
/// 5x5 mesh at 200 mm/s, probe-at with a guarded descent and an eddy Z
/// homing run with no guard stop, and the mesh matches the bed.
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
    // Probe-at at the corners and the middle, each starting with a guarded
    // descent from Z6, and an eddy Z homing (its guarded move to the
    // `xy-position`) from the far corner.
    for (x, y) in [(20.0, 20.0), (280.0, 260.0), (150.0, 150.0), (280.0, 20.0)] {
        m.move_to([None, None, Some(6.0)], 10.0).unwrap();
        m.probe_point(x, y).unwrap();
        assert!(m.guard_stop().is_none());
    }
    m.home(&[Axis::Z]).unwrap();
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
    for (fault, why) in [
        (SimEddyProbeFault::Bus, "I2C transfer to the chip failed"),
        (SimEddyProbeFault::Amplitude, "amplitude too low"),
        (SimEddyProbeFault::Silent, "EddyProbeStale"),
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
        assert!(
            matches!(&e, MachineError::Faulted(m) if m.contains(why)),
            "{e:?}"
        );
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
    // The motor device's account of it: one warning with what it
    // saw of the arming and its link counters, which the telemetry shows.
    let w = m.take_warnings();
    let k: Vec<&String> = w.iter().filter(|l| l.contains("keepalive lost")).collect();
    assert_eq!(k.len(), 1, "{w:?}");
    let line = k[0];
    let main = cfg.devices.iter().position(|d| d.name != "tool").unwrap();
    assert!(
        line.contains(&format!("device `{}`", cfg.devices[main].name)),
        "{line}"
    );
    assert!(line.contains("alives taken this arming: "), "{line}");
    assert!(
        line.contains("device frames: dropped 0, refused 0, alives for no arming 0"),
        "{line}"
    );
    // The last alive came one keepalive timeout (50 ms) and at most a
    // motion tick or two before the stop.
    let last: f64 = line
        .split("last alive: ")
        .nth(1)
        .and_then(|t| t.split(" ms").next())
        .and_then(|t| t.parse().ok())
        .unwrap();
    assert!((50.0..52.0).contains(&last), "{line}");
    // The host relay's account, captured when the report was read.
    assert!(line.contains("\n  relay in from `tool`: "), "{line}");
    assert!(line.contains("\n  relay out to `main`: "), "{line}");
    // A short first line, one indented fact per further line.
    let mut lines = line.lines();
    let first = lines.next().unwrap();
    assert!(first.len() < 80 && !first.contains('('), "{first}");
    assert!(
        lines.all(|l| l.starts_with("  ") && !l.contains('(')),
        "{line}"
    );
    let (snap, _) = m.telemetry_snapshot();
    let dl = snap.devices[main].device_link.clone().unwrap();
    assert_eq!(
        (dl.frames_dropped, dl.rx_bad, dl.alive_unmatched),
        (0, 0, 0)
    );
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
    // At the scan height first (the descent after homing).
    m.probe_point(150.0, 80.0).unwrap();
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
    assert_eq!(gs.travel, GuardedTravel::Travel);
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
    let bed = gs.bed_height.unwrap();
    assert!(
        (bed - (SCAN - G)).abs() <= 1.0 / spm(&cfg, Axis::Z),
        "{gs:?}"
    );
    assert!((gs.trigger_z - SCAN).abs() <= 1.0 / spm(&cfg, Axis::Z));
    // The simulator's bed at the trigger's coil X/Y: g below the scan
    // height within a conversion's averaging.
    assert!((rise(gs.trigger_coil.1) - bed).abs() < 0.05, "{gs:?}");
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
/// slopes below `g / (L + stop path)`. With the default `guard-slope` 2.5 %
/// the guard height of every X/Y travel is `2.5 % x (|offset| 41.23 + 50 x
/// 11 ms) + 0.1` = 1.145 mm (slice 2 after its review; 0.75 in slice 1),
/// so for a slope along X the simulator covers up to 1.145 / 40.2 = 2.85 %
/// (the guarantee, for a
/// slope in any direction, is 2.5 %). The bed is knocked after homing (pivoting
/// about X90, so the guard can trigger inside the X range): at 2.5 % the
/// guard stops with the nozzle about 0.11 mm above the bed (within 0.02 of
/// `g - slope (L + stop path)`); at 3.0 %, past the limit, the nozzle
/// reaches the bed before the coil sees `g`.
#[test]
fn ender_nozzle_leading_covered_slope_is_g_over_the_lead() {
    for (slope, covered) in [(0.025, true), (0.03, false)] {
        let cfg = config("ender3-skr-mini-eddy.kdl");
        let off = cfg.probe_xy_offset();
        assert_eq!(off.0, -40.0);
        let home = cfg.axis(Axis::Z).homing.clone().unwrap().xy.unwrap();
        let scan = cfg.probing.height.z();
        let g = ender_g(&cfg);
        assert!((g - ENDER_G).abs() < 1e-9, "{g}");
        let (m, sim) = bring_up(&cfg, &sim_opts([100.0, 100.0, 30.0]));
        m.home(&[]).unwrap();
        // At the scan height first (the descent at the homing point).
        m.probe_point(home.0 - off.0, home.1 - off.1).unwrap();
        // Rising toward +X, zero at X90 (bed X; at X60 the bed under the
        // coil would already be within the larger g at the start).
        let rise = rise_toward_minus(&sim, 0, -slope, 90.0);
        sim.reset_min_nozzle_gap();
        let e = m.probe_point(230.0, home.1 - off.1).unwrap_err();
        let low = sim.min_nozzle_gap();
        let gs = m.guard_stop().unwrap();
        println!("slope {slope}: {e}\n{gs:?}\nlowest nozzle gap {low:.3}");
        assert!(guard_stopped_msg(&e), "{e}");
        assert_eq!(gs.guard_height, g);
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

/// The Ender's nozzle-leading +X side with the bed tilted before Z homing
/// (the bed at Z 0 under the coil's homing point, X117.5): slice 1's known
/// limit (review finding 1 of ksk-3mdo: with `g` 0.75 the guard could fire
/// only from 2.26 %, the nozzle met the bed from 2.13 %), changed
/// deliberately by slice 2: with the default `guard-slope` 2.5 % the guard
/// height is 1.145 mm, so it fires from (2.5 - 1.145) / 77.5 = 1.75 % and
/// keeps the nozzle off the bed up to the default slope (and in the
/// simulator a little beyond). Below 1.75 % it does not fire and the
/// nozzle cannot reach the bed (that needs 2.13 % at X235).
/// - 1.5 % at X235: no stop, the measurement succeeds, the nozzle above;
/// - 2.2 % at X235 (slice 1: no stop, the nozzle 0.085 mm into the bed):
///   a guard stop with the nozzle above the bed;
/// - 2.5 % (the default slope) and 2.6 % at X230 (slice 1: a stop after
///   the nozzle was 0.3 mm in): a guard stop with the nozzle above it.
#[test]
fn ender_nozzle_leading_side_is_protected_at_the_default_slope() {
    for (slope, x, stops, min_gap) in [
        (0.015, 235.0, false, 0.5),
        (0.022, 235.0, true, 0.2),
        (0.025, 230.0, true, 0.09),
        (0.026, 230.0, true, 0.05),
    ] {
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
        assert!(low > min_gap, "the nozzle came down to {low:.3}");
        if stops {
            let e = r.unwrap_err();
            assert!(guard_stopped_msg(&e), "{e}");
            let gs = m.guard_stop().unwrap();
            assert_eq!(gs.travel, GuardedTravel::Travel);
            assert!((gs.guard_height - ENDER_G).abs() < 1e-9, "{gs:?}");
            assert!(gs.xy_homed);
            assert_eq!(m.homed(), [true, true, true]);
        } else {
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
        // The first guarded move (the Z descent to the scan height) is
        // refused at its arm: nothing moved at all.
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

/// Slice 2: the Z descent to the scan height at the start of a bed
/// measurement is guarded. The bed raised 2.5 mm (Trident, CoreXY, relayed)
/// or 2 mm (Ender test fixture, local coil) after homing, the toolhead
/// lifted to Z6: going down to the scan height would leave the coil 0.5 mm
/// above the bed; the descent stops when the coil reads `g`, X/Y never
/// move and stay homed, Z stays homed and lifts, the record says
/// `Descent`.
#[test]
fn descent_to_the_scan_height_is_guarded() {
    for (name, raise) in [("trident", 2.5), ("fixture", 2.0)] {
        let cfg = if name == "trident" {
            trident("descent")
        } else {
            config("ender3-skr-mini-test-fixture.kdl")
        };
        let scan = cfg.probing.height.z();
        let (m, sim) = up(&cfg, &so(BedSurface::default()));
        let p = m.position().toolhead.map(|v| v.unwrap());
        m.move_to([None, None, Some(6.0)], 10.0).unwrap();
        sim.set_bed_tilt([-raise, 0.0, 0.0]);
        let before = xy_motor_steps(&cfg, &sim);
        sim.reset_min_nozzle_gap();
        let e = m.probe_point(p[0], p[1] + 30.0).unwrap_err();
        let low = sim.min_nozzle_gap();
        let gs = m.guard_stop().unwrap();
        println!("{name}: {e}\n{gs:?}\nlowest nozzle gap {low:.3}");
        assert!(guard_stopped_msg(&e), "{e}");
        assert!(
            s_has(&e, &format!("while Z went down to the scan height Z{scan}")),
            "{e}"
        );
        assert_eq!(gs.travel, GuardedTravel::Descent);
        assert!(!gs.at_start, "{gs:?}");
        // Stopped with the coil about g above the bed: Z about raise + g,
        // never down at the scan height.
        let g = gs.guard_height;
        assert!(
            (gs.stop_z - (raise + g)).abs() < 0.1,
            "{name}: stopped at Z{}, want about {}",
            gs.stop_z,
            raise + g
        );
        assert!(low > g - 0.1, "{name}: nozzle down to {low:.3}");
        assert_eq!(xy_motor_steps(&cfg, &sim), before, "X/Y moved");
        assert!(gs.xy_homed);
        assert_eq!(m.homed(), [true, true, true]);
        assert_eq!(m.state(), State::Ready);
        assert!(gs.z_lifted_to.unwrap() > gs.stop_z + 1.0, "{gs:?}");
        drop(m);
        sim.stop();
    }
}

/// Slice 2: eddy Z homing's move to the Z `xy-position` is guarded. From a
/// point at Z3 the bed rises toward the homing point (knocked after the
/// first homing) so the coil would reach it: the move stops when the coil
/// reads `g`; Z homing fails, the machine Ready, the nozzle never on the
/// bed. A homing that fails after motion unhomes every axis (review
/// finding 2 of ksk-hmok): X, Y and Z not homed whatever the stop speed,
/// the record (`xy_homed` false) and the message say so. Trident (CoreXY,
/// relayed), the Ender with the Eddy USB (cartesian, relayed) and the
/// Ender test fixture (local).
#[test]
fn homing_travel_to_the_xy_position_is_guarded() {
    // (name, nozzle start X Y, axis, slope toward -axis, zero at)
    for (name, start, axis, slope, zero) in [
        ("trident", (150.0, 250.0), 1, 0.025, 270.0),
        ("ender", (200.0, 127.5), 0, 0.07, 160.0),
        ("fixture", (200.0, 117.5), 0, 0.04, 200.0),
    ] {
        let cfg = match name {
            "trident" => trident("homing"),
            "ender" => config("ender3-skr-mini-eddy.kdl"),
            _ => config("ender3-skr-mini-test-fixture.kdl"),
        };
        // The travel at Z3, not 5 mm higher.
        let cfg = no_z_hop(cfg);
        let (m, sim) = up(&cfg, &so(BedSurface::default()));
        m.move_to([Some(start.0), Some(start.1), Some(3.0)], 50.0)
            .unwrap();
        let _ = rise_toward_minus(&sim, axis, slope, zero);
        sim.reset_min_nozzle_gap();
        let e = m.home(&[Axis::Z]).unwrap_err();
        let low = sim.min_nozzle_gap();
        let gs = m.guard_stop().unwrap();
        println!("{name}: {e}\n{gs:?}\nlowest nozzle gap {low:.3}");
        assert!(matches!(e, MachineError::Homing { .. }), "{e:?}");
        assert!(s_has(&e, "travel stopped by the eddy travel guard"), "{e}");
        assert!(s_has(&e, "on the way to the Z homing point"), "{e}");
        assert_eq!(gs.travel, GuardedTravel::Homing);
        assert!(!gs.at_start);
        assert!(low > 0.3, "{name}: nozzle down to {low:.3}");
        assert_eq!(m.homed(), [false, false, false], "{name}");
        assert!(!gs.xy_homed, "{name}: {gs:?}");
        assert!(
            s_has(&e, "X, Y and Z are not homed: home all axes (G28)"),
            "{e}"
        );
        assert_eq!(m.state(), State::Ready);
        drop(m);
        sim.stop();
    }
}

/// Slice 2: Z tilt's travel back to the homing point after its corrections
/// (an eddy Z homing) is guarded: the bed knocked after the last pass,
/// rising toward the homing point, stops it; Z tilt says re-homing Z
/// failed, Z not homed, level by hand.
#[test]
fn z_tilt_travel_back_to_the_homing_point_is_guarded() {
    let cfg = trident("zt-back");
    let tilt = [0.0, 0.0025, -0.002];
    let (m, sim) = up(
        &cfg,
        &SimOptions {
            bed_tilt: tilt,
            ..so(BedSurface::default())
        },
    );
    let s = 0.025;
    let mut knocked = 0;
    let r = m.z_tilt_adjust(&mut |e| {
        if let ZTiltEvent::Probed { round, spread, .. } = e
            && *round >= 1
            && *spread < 0.01
        {
            // The last pass: from the last point (coil X290) the bed now
            // rises toward -X (the homing point's coil at X150).
            knocked += 1;
            sim.reset_min_nozzle_gap();
            sim.set_bed_tilt([tilt[0] - s * 290.0, tilt[1] + s, tilt[2]]);
        }
    });
    let low = sim.min_nozzle_gap();
    let e = r.unwrap_err();
    println!("{e}\n{:?}\nlowest nozzle gap {low:.3}", m.guard_stop());
    assert_eq!(knocked, 1);
    assert!(s_has(&e, "re-homing Z failed"), "{e}");
    assert!(s_has(&e, "travel stopped by the eddy travel guard"), "{e}");
    assert!(s_has(&e, "level the bed by hand first"), "{e}");
    assert_eq!(m.guard_stop().unwrap().travel, GuardedTravel::Homing);
    assert!(low > 0.3, "nozzle down to {low:.3}");
    assert!(!m.homed()[2]);
    assert_eq!(m.state(), State::Ready);
    drop(m);
    sim.stop();
}

/// `guard-height "off"`: no travel is watched. The bed of
/// `bed_beyond_scan_height_stops_the_travel` drives the nozzle into the
/// simulated bed (what the guard prevents), and nothing records a stop.
#[test]
fn guard_off_leaves_the_travels_unwatched() {
    let cfg = trident_with("off", "guard-height \"off\"");
    assert!(cfg.probing.guard.off);
    let (m, sim) = up(&cfg, &so(BedSurface::default()));
    let _ = rise_toward_minus(&sim, 1, 0.035, HOME_COIL.1);
    sim.reset_min_nozzle_gap();
    let r = m.probe_point(150.0, 0.0);
    let low = sim.min_nozzle_gap();
    println!("{r:?}\nlowest nozzle gap {low:.3}");
    assert!(m.guard_stop().is_none());
    assert!(low < 0.0, "the nozzle stayed {low:.3} above the bed");
    if let Err(e) = &r {
        assert!(!guard_stopped_msg(e), "{e}");
    }
    drop(m);
    sim.stop();
}

/// Both settings (the Ender with the default slope 2.5 %): the larger
/// wins, the same in every direction: with `guard-height 0.9` the slope's
/// 1.145 mm toward +X (the nozzle leading 40 mm) and toward -X (the coil
/// leading), with `guard-height 1.2` the distance.
#[test]
fn both_settings_the_larger_wins() {
    for (dist, dir) in [(0.9, 1.0), (0.9, -1.0), (1.2, 1.0)] {
        let cfg = printer_with(
            "both",
            "ender3-skr-mini-eddy.kdl",
            &format!("guard-height {dist}"),
        );
        let want = ENDER_G.max(dist);
        assert!((ender_g(&cfg) - want).abs() < 1e-9);
        let off = cfg.probe_xy_offset();
        let home = cfg.axis(Axis::Z).homing.clone().unwrap().xy.unwrap();
        let (m, sim) = bring_up(&cfg, &sim_opts([100.0, 100.0, 30.0]));
        m.home(&[]).unwrap();
        // Knocked after homing, rising 2.2 % along the travel from the
        // coil's homing point.
        let _ = rise_toward_minus(&sim, 0, -dir * 0.022, home.0);
        sim.reset_min_nozzle_gap();
        let x = if dir > 0.0 { 230.0 } else { 45.0 };
        let e = m.probe_point(x, home.1 - off.1).unwrap_err();
        let gs = m.guard_stop().unwrap();
        println!(
            "distance {dist} dir {dir}: {e}\n{gs:?}\nlowest nozzle gap {:.3}",
            sim.min_nozzle_gap()
        );
        assert!(guard_stopped_msg(&e), "{e}");
        assert!((gs.guard_height - want).abs() < 1e-9, "{gs:?}");
        assert!(sim.min_nozzle_gap() > 0.2);
        drop(m);
        sim.stop();
    }
}

/// The run-time check (`bed_probe`, before any motion; config load checks
/// the same for the configs it loads): a config built in code whose
/// `guard-slope` the probe-at depth (the mesh's `max-range` 1) cannot cover
/// at scan-height 3 is refused, naming the scan-height that would cover it.
#[test]
fn probe_at_refuses_a_slope_its_depth_cannot_cover_at_run_time() {
    let mut cfg = trident("pa-depth");
    // Needs 1.81 mm on its fastest guarded move (Z homing's at an
    // `xy-speed` of the kinematics' 300 mm/s), above 3 - 1 - 0.25 = 1.75.
    assert_eq!(cfg.kinematics.max_velocity, 300.0);
    for a in &mut cfg.axes {
        if let (Axis::Z, Some(h)) = (a.axis, a.homing.as_mut()) {
            h.xy_speed = 300.0;
        }
    }
    cfg.probing.guard.slope_pct = (1.81 - 0.1) / (20.0 + 300.0 * 0.011) * 100.0;
    let (m, sim) = up(&cfg, &so(BedSurface::default()));
    let before = sim.motor_steps();
    let e = m.probe_point(150.0, 200.0).unwrap_err();
    println!("{e}");
    assert!(s_has(&e, "cannot be covered at scan-height 3"), "{e}");
    assert!(s_has(&e, "to at least 3.06 mm"), "{e}");
    assert_eq!(sim.motor_steps(), before);
    assert_eq!(m.state(), State::Ready);
    drop(m);
    sim.stop();
}

/// What the slice 2 guards cost in virtual time: eddy Z homing from the
/// same start with the guard on and off (the move to the `xy-position`),
/// and a probe whose Z descent is guarded vs not. Printed for the report;
/// bounded.
#[test]
fn guard_cost_of_homing_and_descent() {
    let mut t = Vec::new();
    for off in [false, true] {
        let cfg = if off {
            trident_with("cost2-off", "guard-height \"off\"")
        } else {
            trident("cost2-on")
        };
        let (m, sim) = up(&cfg, &so(BedSurface::default()));
        let clk = m.clock();
        m.move_to([Some(150.0), Some(240.0), Some(6.0)], 200.0)
            .unwrap();
        let a = clk.now();
        m.home(&[Axis::Z]).unwrap();
        let home = clk.elapsed(a);
        m.move_to([None, None, Some(6.0)], 10.0).unwrap();
        let a = clk.now();
        m.probe_point(150.0, 80.0).unwrap();
        let descent = clk.elapsed(a);
        t.push((home, descent));
        drop(m);
        sim.stop();
    }
    let dh = t[0].0.saturating_sub(t[1].0);
    let dd = t[0].1.saturating_sub(t[1].1);
    println!(
        "homing Z: guarded {:?}, plain {:?}: +{dh:?}; probe with descent: guarded {:?}, plain {:?}: +{dd:?}",
        t[0].0, t[1].0, t[0].1, t[1].1
    );
    assert!(dh < Duration::from_millis(500), "{dh:?}");
    assert!(dd < Duration::from_millis(400), "{dd:?}");
}

/// The Trident eddy fixture with `replace` applied to its text.
fn trident_text(test: &str, replace: &[(&str, &str)]) -> PrinterConfig {
    let mut text = std::fs::read_to_string(root().join("configs/sim/trident-eddy.kdl")).unwrap();
    for (a, b) in replace {
        assert!(text.contains(a), "{a}");
        text = text.replace(a, b);
    }
    let dir =
        std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("machine-guard-{test}"));
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("printer.kdl");
    std::fs::write(&f, text).unwrap();
    let mut o = opts();
    o.include_dirs.push(root().join("configs/sim"));
    kiseki_machine::sim::with_model_calibration(PrinterConfig::load(&f, &o).unwrap())
}

/// The four printers of the oblique-slope tests: the Ender with the Eddy
/// USB (cartesian, relayed) and the Trident eddy fixture (CoreXY,
/// relayed), each with its coil offset as configured and mirrored.
fn oblique_printer(name: &str) -> PrinterConfig {
    match name {
        "ender" => config("ender3-skr-mini-eddy.kdl"),
        "ender-mirrored" => {
            let text =
                std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini-eddy.kdl"))
                    .unwrap();
            assert!(text.contains("offset x=-40 y=-10"));
            config_text(
                "guard-ender-mirrored",
                &text.replace("offset x=-40 y=-10", "offset x=40 y=10"),
            )
        }
        "ender-fast" => {
            let text =
                std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini-eddy.kdl"))
                    .unwrap();
            let line = "max-velocity 50         // mm/s, kept low for first runs";
            assert!(text.contains(line));
            let xy = "        xy-position 117.5 117.5";
            assert!(text.contains(xy));
            config_text(
                "guard-ender-fast",
                &text
                    .replace(line, "max-velocity 100")
                    .replace(xy, &format!("        xy-speed 100\n{xy}")),
            )
        }
        "trident" => trident("oblique"),
        "trident-mirrored" => trident_text(
            "oblique-mirrored",
            &[("offset x=0 y=20", "offset x=0 y=-20")],
        ),
        _ => unreachable!(),
    }
}

/// Which travel an oblique-slope case watches.
#[derive(Clone, Copy, Debug, PartialEq)]
enum ObliqueMove {
    /// `probe.at`'s X/Y travel at the scan height (after its descent).
    Probe,
    /// Eddy Z homing's move to the Z `xy-position`, at Z3.
    Homing,
}

/// One oblique-slope case (review finding 1 of ksk-hmok): a planar bed of
/// slope `s` rising toward `w = -offset / |offset|`, the direction from
/// the coil to the nozzle, so that everywhere the bed under the nozzle is
/// `s |offset|` higher than under the coil (the worst slope direction for
/// the nozzle, whatever the travel direction); the travel runs at `phi`
/// degrees from `w` (0: along the slope, 90: across it). The bed is tied
/// so that, without a stop, the nozzle meets it `a` mm into the travel,
/// with the coil `>= 1.6 mm` off the bed at the start (no stop at the
/// start, none on the descent, no lift before the homing move). Returns
/// the lowest nozzle gap, the gap predicted from the stop record
/// (`g - s |offset| - s cos(phi) x stop path`) and the record.
fn oblique(
    cfg: &PrinterConfig,
    mv: ObliqueMove,
    s: f64,
    phi_deg: f64,
) -> (f64, f64, Option<GuardStop>) {
    let o = cfg.probe_xy_offset();
    let r = o.0.hypot(o.1);
    let w = (-o.0 / r, -o.1 / r);
    let (sn, cs) = phi_deg.to_radians().sin_cos();
    let u = (w.0 * cs - w.1 * sn, w.0 * sn + w.1 * cs);
    let a = ((1.6 - s * r) / (s * cs)).max(5.0);
    let len = a + 20.0;
    let (xc, yc) = (cfg.axis(Axis::X), cfg.axis(Axis::Y));
    let (start, end, z) = match mv {
        ObliqueMove::Probe => {
            let c = ((xc.min + xc.max) / 2.0, (yc.min + yc.max) / 2.0);
            let st = (c.0 - len / 2.0 * u.0, c.1 - len / 2.0 * u.1);
            (
                st,
                (st.0 + len * u.0, st.1 + len * u.1),
                cfg.probing.height.z(),
            )
        }
        ObliqueMove::Homing => {
            let h = cfg.axis(Axis::Z).homing.clone().unwrap().xy.unwrap();
            let e = (h.0 - o.0, h.1 - o.1);
            ((e.0 - len * u.0, e.1 - len * u.1), e, 3.0)
        }
    };
    for p in [start, end] {
        assert!(
            p.0 >= xc.min && p.0 <= xc.max && p.1 >= yc.min && p.1 <= yc.max,
            "{p:?} outside the X/Y limits"
        );
    }
    let k = (start.0 + a * u.0, start.1 + a * u.1);
    // The homing travel at `z`, not 5 mm higher.
    let cfg = &no_z_hop(cfg.clone());
    let (m, sim) = bring_up(cfg, &sim_opts([100.0, 100.0, 30.0]));
    m.home(&[]).unwrap();
    m.move_to([Some(start.0), Some(start.1), Some(10.0)], 50.0)
        .unwrap();
    if mv == ObliqueMove::Homing {
        m.move_to([None, None, Some(z)], 5.0).unwrap();
    }
    m.wait_idle().ok();
    // gap = c + bx x + by y (a smaller gap is a higher bed): the rise
    // s w.(p - P0) reaches the travel Z at k.
    sim.set_bed_tilt([s * (w.0 * k.0 + w.1 * k.1) - z, -s * w.0, -s * w.1]);
    sim.reset_min_nozzle_gap();
    let res = match mv {
        ObliqueMove::Probe => m.probe_point(end.0, end.1).map(|_| ()),
        ObliqueMove::Homing => m.home(&[Axis::Z]).map(|_| ()),
    };
    let low = sim.min_nozzle_gap();
    let gs = m.guard_stop();
    println!("{mv:?} slope {s} phi {phi_deg}: {res:?}\n{gs:?}\nlowest nozzle gap {low:.3}");
    let predicted = gs.as_ref().map_or(f64::NAN, |gs| {
        let path =
            (gs.stop_nozzle.0 - gs.trigger_nozzle.0).hypot(gs.stop_nozzle.1 - gs.trigger_nozzle.1);
        gs.guard_height - s * r - s * cs * path
    });
    if let Some(gs) = &gs {
        let want = if mv == ObliqueMove::Probe {
            GuardedTravel::Travel
        } else {
            GuardedTravel::Homing
        };
        assert_eq!(gs.travel, want, "{gs:?}");
        assert!(!gs.at_start, "{gs:?}");
        assert!(
            res.as_ref()
                .is_err_and(|e| s_has(e, "travel stopped by the eddy travel guard"))
        );
    }
    assert_eq!(m.state(), State::Ready);
    drop(m);
    sim.stop();
    (low, predicted, gs)
}

/// Review finding 1 of ksk-hmok: the slope's guard height of an X/Y travel
/// (and of the homing move) does not depend on the travel's direction. A
/// bed sloped at the default 2.5 % toward the nozzle side of the coil,
/// travelled along, diagonally to and mostly across (70 degrees) that
/// slope: the guard stops every travel with the nozzle above the bed, at
/// the gap `g - s |offset| - s cos(phi) x stop path` (within 0.03 mm). Just
/// over what the guard height covers (`(g - 0.1) / (|offset| + v x 11 ms)`:
/// Ender 2.5 %, Trident fixture 4.05 %; the simulator's stop path is
/// shorter than 11 ms), the nozzle meets the bed before the coil reads `g`
/// (Ender 3 %, Trident 5.5 %): the documented limit. Cartesian and CoreXY,
/// each offset as configured and mirrored.
fn oblique_cases(name: &str, over: f64) {
    let cfg = oblique_printer(name);
    for (mv, phi) in [
        (ObliqueMove::Probe, 0.0),
        (ObliqueMove::Probe, 45.0),
        (ObliqueMove::Probe, 70.0),
        (ObliqueMove::Homing, 70.0),
    ] {
        let (low, predicted, gs) = oblique(&cfg, mv, 0.025, phi);
        assert!(gs.is_some(), "{name} {mv:?} phi {phi}: no stop");
        assert!(
            low > 0.05,
            "{name} {mv:?} phi {phi}: nozzle down to {low:.3}"
        );
        assert!(
            (low - predicted).abs() < 0.03,
            "{name} {mv:?} phi {phi}: {low:.3} vs predicted {predicted:.3}"
        );
    }
    let (low, _, _) = oblique(&cfg, ObliqueMove::Probe, over, 70.0);
    assert!(
        low < 0.0,
        "{name} at {over}: the nozzle stayed {low:.3} above the bed"
    );
}

#[test]
fn oblique_slope_ender() {
    oblique_cases("ender", 0.03);
}

#[test]
fn oblique_slope_ender_mirrored_offset() {
    oblique_cases("ender-mirrored", 0.03);
}

#[test]
fn oblique_slope_trident() {
    oblique_cases("trident", 0.055);
}

#[test]
fn oblique_slope_trident_mirrored_offset() {
    oblique_cases("trident-mirrored", 0.055);
}

/// Review findings 2 and 3 of ksk-hmok, on the Ender with the Eddy USB
/// from power-on (Z not homed, nozzle 3 mm up), the bed rising 6 % toward
/// +Y (the nozzle leads the coil by 10 mm in Y, 0.6 mm: covered), so eddy Z homing's move to its
/// `xy-position` is stopped by the guard:
/// 1. `G28`: the stop fails Z homing after motion, so every axis is
///    unhomed; the record (`xy_homed` false) and the message say so. Z (not
///    homed) is lifted blind once, by homing's lift (4 mm).
/// 2. `G28` again: stopped again further on; Z is not lifted blind a
///    second time (at most one blind lift until Z homes), the message says
///    how to raise it, and to raise it before homing all axes.
/// 3. `G28 X Y`, the bed raised under the coil, `G28 Z`: the coil reads
///    near before the move, the lift it would need is refused, nothing
///    moves. A bare `G28` then: X and Y home, Z is refused, every axis is
///    unhomed and the message says so ("Z did not move", not "nothing
///    moved").
/// 4. A flat bed: `G28 Z` homes; after a release, a new stop lifts again
///    (the count starts afresh once Z has homed).
///
/// Across 1-3 Z went up by one lift, not three. The guard's lifts alone:
/// without Z's hop.
#[test]
fn guard_stop_in_g28_unhomes_every_axis_and_lifts_an_unhomed_z_blind_once() {
    let cfg = no_z_hop(config("ender3-skr-mini-eddy.kdl"));
    // Nozzle at Y10 (the coil at Y0, where the bed is at the frame's 0).
    let (m, sim) = bring_up(&cfg, &sim_opts([100.0, 10.0, 3.0]));
    // gap = c + bx x + by y: the bed rises 0.06 x bed Y.
    let tilt = [0.0, 0.0, -0.06];
    sim.set_bed_tilt(tilt);
    let z0 = sim.toolhead()[2];
    sim.reset_min_nozzle_gap();
    // 1.
    let e = m.home(&[]).unwrap_err();
    let gs = m.guard_stop().unwrap();
    println!("1: {e}\n{gs:?}");
    assert!(
        matches!(e, MachineError::Homing { axis: Axis::Z, .. }),
        "{e:?}"
    );
    assert!(guard_stopped_text(&e), "{e}");
    assert_eq!(gs.travel, GuardedTravel::Homing);
    assert!(gs.stop_speed <= KEEP_HOMED_SPEED + 1e-9, "{gs:?}");
    assert_eq!(m.homed(), [false, false, false]);
    assert!(!gs.xy_homed, "{gs:?}");
    assert!(gs.bed_height.is_none());
    assert!(
        s_has(&e, "X, Y and Z are not homed: home all axes (G28)"),
        "{e}"
    );
    assert!(s_has(&e, "Z lifted by 4 mm (Z not homed)"), "{e}");
    let z1 = sim.toolhead()[2];
    assert!((z1 - z0 - 4.0).abs() < 0.01, "{z0} -> {z1}");
    // 2.
    let e = m.home(&[]).unwrap_err();
    let gs = m.guard_stop().unwrap();
    println!("2: {e}\n{gs:?}");
    assert!(guard_stopped_text(&e), "{e}");
    assert!(gs.z_lifted_to.is_none(), "{gs:?}");
    assert!(
        s_has(
            &e,
            "Z not lifted (Z is not homed and was already lifted blind once"
        ),
        "{e}"
    );
    assert!(s_has(&e, "FORCE_MOVE Z=<mm>"), "{e}");
    // Delta review finding 1: Z was not lifted, so the closing advice
    // raises Z before it homes X/Y (which the guard does not watch).
    let s = e.to_string();
    assert!(
        !s.contains("X, Y and Z are not homed: home all axes"),
        "{s}"
    );
    let raise = s.rfind("raise Z first").expect(&s);
    assert!(raise < s.rfind("home all axes (G28)").unwrap(), "{s}");
    assert_eq!(m.homed(), [false, false, false]);
    assert!((sim.toolhead()[2] - z1).abs() < 1e-6);
    assert!(sim.min_nozzle_gap() > 0.3, "{}", sim.min_nozzle_gap());
    // 3.
    m.home(&[Axis::X, Axis::Y]).unwrap();
    // The coil at the corner (bed Y-10) about 1 mm off the bed.
    sim.set_bed_tilt([1.0 - z1 - 0.6, 0.0, -0.06]);
    let before = sim.motor_steps();
    let e = m.home(&[Axis::Z]).unwrap_err();
    println!("3: {e}");
    assert!(matches!(e, MachineError::Refused(_)), "{e:?}");
    assert!(s_has(&e, "it is not lifted blind again"), "{e}");
    assert!(s_has(&e, "Z did not move"), "{e}");
    assert!(!s_has(&e, "nothing moved"), "{e}");
    // Review finding 4 of ksk-ipvt: X and Y stay homed, so homing Z alone
    // is the advice.
    assert!(s_has(&e, "reads well above the bed, then home Z"), "{e}");
    assert!(!s_has(&e, "home all axes"), "{e}");
    assert_eq!(sim.motor_steps(), before);
    assert_eq!(m.homed(), [true, true, false]);
    assert!((sim.toolhead()[2] - z1).abs() < 1e-6);
    // 3b. Delta review finding 3: a bare `G28` homes X and Y first, then
    // refuses Z: the message must not say nothing moved, and says every
    // axis is unhomed. A flat bed 1 mm under the nozzle and the coil.
    sim.set_bed_tilt([1.0 - z1, 0.0, 0.0]);
    let e = m.home(&[]).unwrap_err();
    println!("3b: {e}");
    assert!(
        matches!(e, MachineError::Homing { axis: Axis::Z, .. }),
        "{e:?}"
    );
    assert!(s_has(&e, "Z did not move"), "{e}");
    assert!(!s_has(&e, "nothing moved"), "{e}");
    assert!(s_has(&e, "every axis is unhomed"), "{e}");
    // Review finding 4 of ksk-ipvt: every axis is unhomed, so `G28 Z`
    // would be refused for X and Y: the advice homes all axes.
    assert!(
        s_has(&e, "reads well above the bed, then home all axes (G28)"),
        "{e}"
    );
    assert!(!s_has(&e, "then home Z"), "{e}");
    assert_eq!(m.homed(), [false, false, false]);
    assert!((sim.toolhead()[2] - z1).abs() < 1e-6);
    // Following it: `G28 Z` alone is refused (X and Y unhomed); a bare
    // `G28` is what works (after raising Z, step 4).
    let e = m.home(&[Axis::Z]).unwrap_err();
    assert!(s_has(&e, "home X and Y first"), "{e}");
    m.home(&[Axis::X, Axis::Y]).unwrap();
    // 4.
    sim.set_bed_tilt([0.0; 3]);
    m.home(&[Axis::Z]).unwrap();
    assert_eq!(m.homed(), [true, true, true]);
    // Back over the low side before the bed tilts again.
    m.move_to([Some(100.0), Some(10.0), Some(4.0)], 50.0)
        .unwrap();
    m.disable().unwrap();
    m.enable().unwrap();
    sim.set_bed_tilt(tilt);
    let z2 = sim.toolhead()[2];
    sim.reset_min_nozzle_gap();
    let e = m.home(&[]).unwrap_err();
    println!("4: {e}");
    assert!(s_has(&e, "Z lifted by 4 mm (Z not homed)"), "{e}");
    assert!((sim.toolhead()[2] - z2 - 4.0).abs() < 0.01);
    assert!(sim.min_nozzle_gap() > 0.3, "{}", sim.min_nozzle_gap());
    drop(m);
    sim.stop();
}

/// Delta review finding 2 of ksk-hmok: the blind lift before eddy Z
/// homing's move counts before it runs, so an abort part way through it
/// uses it up. The Ender, Z not homed, the coil about 1 mm over a flat bed
/// at the X/Y home corner: `G28 Z` lifts blind, an abort 1 mm into the lift
/// faults the machine; after `M999` and `G28 X Y`, with the bed near the
/// coil again, `G28 Z` is refused with no Z motion (before the fix it
/// lifted blind a second time). The guard's lift alone: without Z's hop.
#[test]
fn an_aborted_blind_lift_before_the_homing_move_still_counts() {
    let cfg = no_z_hop(config("ender3-skr-mini-eddy.kdl"));
    let (m, sim) = bring_up(&cfg, &sim_opts([100.0, 10.0, 3.0]));
    m.home(&[Axis::X, Axis::Y]).unwrap();
    let z0 = sim.toolhead()[2];
    // gap = z + c: the bed 1 mm under the coil (and the nozzle).
    sim.set_bed_tilt([1.0 - z0, 0.0, 0.0]);
    let r = std::thread::scope(|s| {
        let h = m
            .clock()
            .spawn_scoped(s, "aborter", || {
                for _ in 0..30_000 {
                    if sim.toolhead()[2] > z0 + 1.0 {
                        m.abort();
                        return;
                    }
                    m.clock().sleep(Duration::from_millis(1));
                }
                panic!("the blind lift never started");
            })
            .unwrap();
        let r = m.home(&[Axis::Z]);
        h.join().unwrap();
        r
    });
    println!("aborted: {r:?}");
    assert!(matches!(r, Err(MachineError::Faulted(_))), "{r:?}");
    let z1 = sim.toolhead()[2];
    assert!(z1 > z0 + 1.0 && z1 < z0 + 4.0, "{z0} -> {z1}");
    m.recover().unwrap();
    m.home(&[Axis::X, Axis::Y]).unwrap();
    let z1 = sim.toolhead()[2];
    sim.set_bed_tilt([1.0 - z1, 0.0, 0.0]);
    let before = sim.motor_steps();
    let e = m.home(&[Axis::Z]).unwrap_err();
    println!("again: {e}");
    assert!(matches!(e, MachineError::Refused(_)), "{e:?}");
    assert!(s_has(&e, "it is not lifted blind again"), "{e}");
    assert_eq!(sim.motor_steps(), before);
    assert!((sim.toolhead()[2] - z1).abs() < 1e-6);
    drop(m);
    sim.stop();
}

fn guard_stopped_text(e: &MachineError) -> bool {
    s_has(e, "travel stopped by the eddy travel guard")
}

/// Review finding 4 of ksk-hmok: eddy Z homing's guarded move runs at its
/// `xy-speed` (at most the kinematics' `max-velocity`) and its guard height
/// uses that speed, the same the load check uses (`GuardSpeeds`). The
/// Ender with `max-velocity 100` and `xy-speed 100` (probing speed 50): the homing move's guard height is 2.5 % x
/// (41.23 + 100 x 11 ms) + 0.1 = 1.158 mm, the probe travel's 1.145; the
/// homing move stops with the nozzle above a 2.5 % bed across it.
#[test]
fn homing_move_guard_height_uses_its_xy_speed() {
    use kiseki_config::probing::GuardSpeeds;
    let cfg = oblique_printer("ender-fast");
    let sp = GuardSpeeds::of(
        &cfg.probing,
        cfg.axis(Axis::Z),
        cfg.kinematics.max_velocity,
        cfg.eddy_probe.as_ref().unwrap().extra_trigger_s(),
    );
    assert_eq!((sp.travel, sp.homing), (50.0, 100.0));
    let off = cfg.probe_xy_offset();
    let want = cfg.probing.guard.slope_height(sp.needs(off)[1]);
    assert!((want - (0.025 * (off.0.hypot(off.1) + 1.1) + 0.1)).abs() < 1e-12);
    let (low, predicted, gs) = oblique(&cfg, ObliqueMove::Homing, 0.025, 70.0);
    let gs = gs.unwrap();
    assert!((gs.guard_height - want).abs() < 1e-12, "{gs:?}");
    assert!(gs.guard_height > ENDER_G);
    assert!(
        low > 0.05 && (low - predicted).abs() < 0.03,
        "{low} vs {predicted}"
    );
}

/// Each trigger sample after the first stops a guarded move one conversion
/// later, and its guard height counts that. The Ender with 8 samples and a
/// Z homing speed of 10 mm/s goes down to the scan height over a bed that
/// rises by the default 2.5 % from the coil to the nozzle: the nozzle stops
/// above it. The 28 ms more take 0.28 mm, more than the clearance alone.
#[test]
fn trigger_samples_count_in_the_descents_guard_height() {
    let mut text =
        std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini-eddy.kdl")).unwrap();
    for (a, b) in [
        (
            "    sample-rate 250",
            "    trigger-samples 8\n    sample-rate 250",
        ),
        ("        speed 5  ", "        speed 10  "),
        ("\n    max-velocity 5\n", "\n    max-velocity 10\n"),
        ("    scan-height 2.5 ", "    scan-height 2.8 "),
    ] {
        assert_eq!(text.matches(a).count(), 1, "{a}");
        text = text.replace(a, b);
    }
    let cfg = config_text("guard-descent-samples", &text);
    let (m, sim) = up(&cfg, &so(BedSurface::default()));
    m.move_to([None, None, Some(8.0)], 10.0).unwrap();
    let p = m.position().toolhead.map(|v| v.unwrap());
    let o = cfg.probe_xy_offset();
    let r = o.0.hypot(o.1);
    // A smaller gap is a higher bed: 3 mm under the nozzle, 1.03 mm less
    // under the coil.
    let k = (0.025 * o.0 / r, 0.025 * o.1 / r);
    sim.set_bed_tilt([-3.0 - k.0 * p[0] - k.1 * p[1], k.0, k.1]);
    sim.reset_min_nozzle_gap();
    let e = m.probe_point(p[0] + o.0, p[1] + o.1).unwrap_err();
    let low = sim.min_nozzle_gap();
    let gs = m.guard_stop().unwrap();
    println!("{e}\n{gs:?}\nlowest nozzle gap {low:.3}");
    assert!(guard_stopped_msg(&e), "{e}");
    assert_eq!(gs.travel, GuardedTravel::Descent);
    assert!(!gs.at_start, "{gs:?}");
    let stop = 0.011 + 7.0 * cfg.eddy_probe.as_ref().unwrap().conversion_s();
    let want = 0.025 * r + 10.0 * stop + 0.1;
    assert!((gs.guard_height - want).abs() < 1e-9, "{gs:?} {want}");
    assert!(low > 0.08, "nozzle down to {low:.3}");
    drop(m);
    sim.stop();
}
