// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Eddy-current probe end to end on the simulator, in virtual time
//! (`docs/eddy-probe.md`): calibration by the paper procedure, then Z
//! homing against it; eddy probe faults during the approach; a start near the
//! bed; refusals without a calibration; refused fits.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common;
use common::*;
use kiseki_config::Axis;
use kiseki_config::eddy_probe::MapHeight;
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::*;
use kiseki_sim::SimEddyProbeFault;
use std::time::Duration;

/// Physical toolhead Z at which the nozzle touches the simulated bed: not
/// 0, so the tests prove that Z comes from the eddy probe, not the start.
const BED_Z: f64 = 0.37;
/// Stated Z homing tolerance on the simulator, mm.
const HOME_TOL: f64 = 0.010;
/// The host's keepalive timeout of a cross-device group
/// (`kiseki_host::trigger::Keepalive::default`, 50 ms): without alives the
/// motor device stops its motors within it.
const KEEPALIVE_BOUND_MS: f64 = 50.0;

/// The Ender 3 example in its own directory, with NO calibration (the
/// test's own run writes its saved data, `printer.saved-data.kdl`, there).
fn uncalibrated(test: &str) -> kiseki_config::PrinterConfig {
    let text =
        std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
            .unwrap();
    let mut cfg = config_text(&format!("eddy-probe-{test}"), &text);
    // `config_text` injects the simulator's model calibration: remove it
    // and any file an earlier run left.
    let _ = std::fs::remove_file(&cfg.saved_data);
    assert!(cfg.saved_data.ends_with("printer.saved-data.kdl"));
    let p = cfg.eddy_probe.as_mut().unwrap();
    p.calibration = None;
    cfg
}

/// The Ender 3 example with the model calibration (no `home-max-approach`:
/// the unhomed approach may run the whole Z travel, user decision
/// 2026-12-02).
fn ender() -> kiseki_config::PrinterConfig {
    config("ender3-skr-mini-test-fixture.kdl")
}

/// The same with the optional tighter bound `home-max-approach 10`.
fn tight_bound() -> kiseki_config::PrinterConfig {
    let mut cfg = ender();
    cfg.eddy_probe.as_mut().unwrap().max_approach = Some(10.0);
    cfg
}

fn opts(z: f64) -> SimOptions {
    let mut so = sim_opts([30.0, 25.0, z]);
    so.bed_z = BED_Z;
    so
}

/// Nozzle height above the simulated bed.
fn height(sim: &SimPrinter) -> f64 {
    sim.toolhead()[2] - BED_Z
}

/// The paper test: force-move Z down until the nozzle is within 20 µm above the
/// bed, coarse steps first. Returns the true height at the end.
fn paper(m: &Machine, sim: &SimPrinter) -> f64 {
    for step in [1.0, 0.1, 0.02] {
        while height(sim) > step * 1.2 {
            m.force_move([None, None, Some(-step)], None).unwrap();
        }
    }
    let h = height(sim);
    assert!((0.0..=0.03).contains(&h), "{h}");
    h
}

#[test]
fn calibrate_then_home_z_within_tolerance() {
    let cfg = uncalibrated("calibrate");
    let (m, sim) = bring_up(&cfg, &opts(12.0));
    m.home(&[Axis::X, Axis::Y]).unwrap();
    // Not calibrated: Z homing refuses before anything moves.
    let before = sim.motor_steps();
    let e = m.home(&[Axis::Z]).unwrap_err();
    assert!(
        matches!(e, MachineError::Refused(ref s) if s.contains("not calibrated")),
        "{e}"
    );
    assert_eq!(sim.motor_steps(), before);
    let r = m.eddy_probe_calibrate_start().unwrap();
    println!("start: {r}");
    assert_eq!(r.height, None);
    assert!(!m.homed()[2]);
    // X/Y stay at the calibration point during the session.
    let before = sim.motor_steps();
    assert!(matches!(
        m.force_move([Some(1.0), None, None], None),
        Err(MachineError::Refused(_))
    ));
    assert_eq!(sim.motor_steps(), before);
    let h0 = paper(&m, &sim);
    let rep = m.eddy_probe_calibrate_accept().unwrap();
    println!(
        "calibration: {} points, RMS {:.5} mm, largest {:.5} mm, {:.0}..{:.0} Hz, warnings {:?}, paper height {h0:.4}",
        rep.map.points.len(),
        rep.map.rms,
        rep.map.max_residual,
        rep.map.f_lo,
        rep.map.f_hi,
        rep.warnings
    );
    assert!(rep.map.rms < 0.005, "{}", rep.map.rms);
    assert!(rep.file.is_file());
    assert!(!m.homed()[2], "calibration leaves Z unhomed");
    // Off the bed again, as high as a homing of Z ends.
    let up = cfg.eddy_probe.as_ref().unwrap().trigger_height
        + cfg.axis(Axis::Z).homing.as_ref().unwrap().retract;
    let gap = height(&sim) - h0;
    assert!((gap - up).abs() < 0.01, "{gap} {up}");
    // Home Z from high up: Z is then the height above the paper-test zero.
    m.move_to([Some(60.0), Some(70.0), None], 100.0).unwrap();
    let r = m.home(&[Axis::Z]).unwrap();
    println!("{:?}", r[0].eddy_probe);
    let mut worst = 0.0f64;
    for k in 0..3 {
        let z = m.position().toolhead[2].unwrap();
        let truth = height(&sim) - h0;
        let err = z - truth;
        println!(
            "home {k}: Z {z:.5}, true {truth:.5}, error {:+.2} um",
            err * 1e3
        );
        assert!(err.abs() < HOME_TOL, "Z error {err}");
        assert!(
            (z - 4.0).abs() < 0.01,
            "retract to trigger 2 + retract 2: {z}"
        );
        worst = worst.max(err.abs());
        m.move_to([None, None, Some(30.0 + 10.0 * k as f64)], 5.0)
            .unwrap();
        m.home(&[Axis::Z]).unwrap();
    }
    println!("worst Z homing error {:.2} um", worst * 1e3);
    // Never touched the bed during homing (the paper test went lowest).
    let p = sim.eddy_probe().unwrap();
    let low = p.lock().unwrap().min_height;
    assert!(low >= h0 - 1e-9, "{low}");
    // The saved data loads with the config and matches.
    assert_eq!(rep.file, cfg.saved_data);
    let saved = std::fs::read_to_string(&rep.file).unwrap();
    assert!(
        saved.contains(
            "depends-on eddy-probe \"eddy\" {\n        chip \"ldc1612\" address=42 channel=0\n"
        ),
        "{saved}"
    );
    let back = kiseki_config::PrinterConfig::load(&cfg.file, &opts_load()).unwrap();
    assert!(
        back.warnings.iter().all(|w| !w.message.contains("skipped")),
        "{:?}",
        back.warnings
    );
    let bp = back.eddy_probe.unwrap();
    assert_eq!(bp.calibration, Some(rep.map.clone()));
    // Another drive current: the saved calibration is skipped with a
    // warning, the probe is not calibrated, Z homing refuses.
    let text = std::fs::read_to_string(&cfg.file).unwrap();
    let changed = text.replacen("    drive-current 15 ", "    drive-current 16 ", 1);
    assert_ne!(text, changed, "the fixture's drive-current line changed");
    std::fs::write(&cfg.file, changed).unwrap();
    let back = kiseki_config::PrinterConfig::load(&cfg.file, &opts_load()).unwrap();
    assert!(back.eddy_probe.as_ref().unwrap().calibration.is_none());
    assert!(
        back.warnings.iter().any(|w| w
            .message
            .contains("skipped this `eddy-probe \"eddy\"` block")
            && w.message
                .contains("`drive-current 15`, but here it is `drive-current 16`")),
        "{:?}",
        back.warnings
    );
    drop(m);
    sim.stop();
}

fn opts_load() -> kiseki_config::LoadOptions {
    let mut o = common::opts();
    o.board_dirs.push(root().join("configs/sim"));
    o
}

/// User decision 2026-12-02: force-move takes any distance on any axis,
/// homed or not, with no budget; every moved axis becomes unhomed.
#[test]
fn force_move_any_distance_unhomes_the_moved_axes() {
    let cfg = uncalibrated("force");
    let (m, sim) = bring_up(&cfg, &opts(40.0));
    // Unhomed Z: one 30 mm move down, then 25 up, no budget.
    let z0 = sim.toolhead()[2];
    m.force_move([None, None, Some(-30.0)], None).unwrap();
    assert!((z0 - sim.toolhead()[2] - 30.0).abs() < 0.01);
    m.force_move([None, None, Some(25.0)], None).unwrap();
    assert!((z0 - sim.toolhead()[2] - 5.0).abs() < 0.01);
    // Homed X and Y: a combined X/Y move unhomes both, Z untouched.
    m.home(&[Axis::X, Axis::Y]).unwrap();
    assert!(m.homed()[0] && m.homed()[1]);
    let t = sim.toolhead();
    m.force_move([Some(-10.0), Some(5.0), None], None).unwrap();
    let t2 = sim.toolhead();
    assert!((t2[0] - t[0] + 10.0).abs() < 0.01, "{t:?} {t2:?}");
    assert!((t2[1] - t[1] - 5.0).abs() < 0.01, "{t:?} {t2:?}");
    assert!((t2[2] - t[2]).abs() < 1e-6, "{t:?} {t2:?}");
    assert!(!m.homed()[0] && !m.homed()[1]);
    // Only X moved: Y stays homed.
    m.home(&[Axis::X, Axis::Y]).unwrap();
    m.force_move([Some(-2.0), None, None], None).unwrap();
    assert!(!m.homed()[0] && m.homed()[1]);
    // Not a number: refused before motion.
    let a = sim.motor_steps();
    assert!(matches!(
        m.force_move([None, None, Some(f64::NAN)], None),
        Err(MachineError::Refused(_))
    ));
    assert_eq!(a, sim.motor_steps());
    // A refused move that never started (too long to plan) leaves the
    // axes homed (ksk-nbu7 review 1).
    m.home(&[Axis::X, Axis::Y]).unwrap();
    let a = sim.motor_steps();
    assert!(matches!(
        m.force_move([Some(1e300), None, None], None),
        Err(MachineError::Refused(_))
    ));
    assert!(m.homed()[0], "a refused force-move must not unhome");
    assert_eq!(a, sim.motor_steps());
    // Speed: default 5 mm/s, `speed` overrides (capped by the axis limits),
    // zero, negative and non-finite are refused before motion.
    let d = m
        .force_move([Some(-1.0), None, None], None)
        .unwrap()
        .duration;
    let f = m
        .force_move([Some(1.0), None, None], Some(10.0))
        .unwrap()
        .duration;
    assert!(d > 1.5 * f, "default {d} s vs 10 mm/s {f} s");
    let a = sim.motor_steps();
    for bad in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        assert!(
            matches!(
                m.force_move([Some(1.0), None, None], Some(bad)),
                Err(MachineError::Refused(_))
            ),
            "{bad}"
        );
    }
    assert_eq!(a, sim.motor_steps());
    // Nothing to move: fine, nothing moves.
    m.force_move([None, None, None], None).unwrap();
    assert_eq!(a, sim.motor_steps());
    drop(m);
    sim.stop();
}

/// Home Z with the model calibration while a fault hits the eddy probe after
/// `after` of the approach; the machine's fault must say `why`.
fn fault_mid_approach(fault: SimEddyProbeFault, why: &str) {
    let cfg = ender();
    let (m, sim) = bring_up(&cfg, &opts(60.0));
    m.home(&[Axis::X, Axis::Y]).unwrap();
    let p = sim.eddy_probe().unwrap();
    let (r, z_at) = std::thread::scope(|s| {
        let h = m
            .clock()
            .spawn_scoped(s, "op", || m.home(&[Axis::Z]))
            .unwrap();
        // The stationary reading and the start: then well into the
        // approach (5 mm/s from about 60 mm).
        m.clock().sleep(Duration::from_secs(3));
        // The approach moves in 1 mm steps with a reading between them:
        // inject while a step is moving, so the device's own stop is what
        // is tested.
        let mut last = sim.motor_steps();
        for _ in 0..1000 {
            m.clock().sleep(Duration::from_millis(1));
            let now = sim.motor_steps();
            if now != last {
                break;
            }
            last = now;
        }
        assert_ne!(last, sim.motor_steps(), "Z never moving");
        let z_at = height(&sim);
        p.lock().unwrap().fault = fault;
        (h.join().unwrap(), z_at)
    });
    let stop = height(&sim);
    println!("{fault:?}: fault at {z_at:.3} mm, stopped at {stop:.3} mm: {r:?}");
    assert!(z_at > 30.0, "{z_at}");
    assert!(
        matches!(&r, Err(MachineError::Faulted(m)) if m.contains(why)),
        "an eddy probe fault during the approach faults and says why: {r:?}"
    );
    assert!(matches!(m.state(), State::Faulted(_)));
    assert!(!m.homed()[2]);
    // Stopped within the stale bound plus the stop path (about 0.13 mm at
    // 5 mm/s), nowhere near the bed.
    assert!(z_at - stop < 0.3, "kept moving {:.3} mm", z_at - stop);
    let a = sim.motor_steps();
    m.clock().sleep(Duration::from_millis(200));
    assert_eq!(a, sim.motor_steps(), "still moving");
    drop(m);
    sim.stop();
}

/// A device halted from outside while an approach step moves: the step
/// ends short with no trigger, which is reported as the halt it is (the
/// machine Faulted), not as a probe that did not find the bed.
#[test]
fn a_device_halted_from_outside_mid_approach_faults_and_says_so() {
    let cfg = ender();
    let (m, sim) = bring_up(&cfg, &opts(60.0));
    m.home(&[Axis::X, Axis::Y]).unwrap();
    let r = std::thread::scope(|s| {
        let h = m
            .clock()
            .spawn_scoped(s, "op", || m.home(&[Axis::Z]))
            .unwrap();
        m.clock().sleep(Duration::from_secs(3));
        let mut last = sim.motor_steps();
        for _ in 0..1000 {
            m.clock().sleep(Duration::from_millis(1));
            let now = sim.motor_steps();
            if now != last {
                break;
            }
            last = now;
        }
        assert_ne!(last, sim.motor_steps(), "Z never moving");
        sim.device(0).halt_device();
        h.join().unwrap()
    });
    let e = r.unwrap_err();
    println!("{e}");
    assert!(matches!(e, MachineError::Faulted(_)), "{e:?}");
    assert!(e.to_string().contains("halted"), "{e}");
    assert!(matches!(m.state(), State::Faulted(_)));
    assert!(!m.homed()[2]);
    drop(m);
    sim.stop();
}

#[test]
fn bus_error_mid_approach_stops_and_faults() {
    fault_mid_approach(SimEddyProbeFault::Bus, "I2C transfer to the chip failed");
}

#[test]
fn silent_eddy_probe_mid_approach_stops_and_faults() {
    fault_mid_approach(SimEddyProbeFault::Silent, "EddyProbeStale");
}

#[test]
fn amplitude_error_mid_approach_stops_and_faults() {
    fault_mid_approach(SimEddyProbeFault::Amplitude, "amplitude too low");
}

#[test]
fn near_the_bed_lifts_first_and_stuck_near_refuses() {
    let cfg = ender();
    // Without the hop, which would lift it out of range first: 1 mm above
    // the bed, below trigger 2 + safe-start 1.
    let cfg = no_z_hop(cfg);
    let (m, sim) = bring_up(&cfg, &opts(BED_Z + 1.0));
    m.home(&[Axis::X, Axis::Y]).unwrap();
    let r = m.home(&[Axis::Z]).unwrap();
    assert!(r[0].approaches[0].backed_off, "lifted first: {r:?}");
    let err = m.position().toolhead[2].unwrap() - height(&sim);
    assert!(err.abs() < HOME_TOL, "{err}");
    let low = sim.eddy_probe().unwrap().lock().unwrap().min_height;
    // The lowest point was the start: the lift went up first.
    assert!(low >= 0.99, "{low}");
    drop(m);
    sim.stop();
    // An eddy probe frozen at a near-bed value: lift once (bounded), then refuse.
    let (m, sim) = bring_up(&cfg, &opts(BED_Z + 1.0));
    m.home(&[Axis::X, Axis::Y]).unwrap();
    m.clock().sleep(Duration::from_millis(50));
    sim.eddy_probe().unwrap().lock().unwrap().fault = SimEddyProbeFault::Stuck;
    let z0 = sim.toolhead()[2];
    let e = m.home(&[Axis::Z]).unwrap_err();
    println!("{e}");
    assert!(e.to_string().contains("still reads near the bed"), "{e}");
    let lifted = sim.toolhead()[2] - z0;
    // Lift = max(2 x retract, trigger + safe-start + 1) = 4 mm, upwards only.
    assert!((lifted - 4.0).abs() < 0.01, "{lifted}");
    assert!(!m.homed()[2]);
    drop(m);
    sim.stop();
}

#[test]
fn reading_through_the_model_calibration() {
    let cfg = ender();
    let (m, sim) = bring_up(&cfg, &opts(BED_Z + 2.5));
    let st = m.eddy_probe_status().unwrap();
    let r = st.reading.unwrap().unwrap();
    println!("{r}");
    let Some(MapHeight::Height(h)) = r.height else {
        panic!("{r}")
    };
    assert!((h - 2.5).abs() < 0.005, "{h}");
    assert!(r.errors == 0 && r.samples >= 20, "{r}");
    drop(m);
    sim.stop();
}

#[test]
fn noisy_or_reversed_eddy_probe_calibration_is_refused() {
    for (name, spec, want) in [
        (
            "noisy",
            kiseki_sim::SimEddyProbeSpec {
                noise_hz: 20_000.0,
                ..Default::default()
            },
            "RMS",
        ),
        (
            "reversed",
            kiseki_sim::SimEddyProbeSpec {
                delta: -3.0e5,
                f_far: 3.3e6,
                ..Default::default()
            },
            "monotonic",
        ),
    ] {
        let cfg = uncalibrated(name);
        let mut so = opts(8.0);
        so.eddy_probe_spec = Some(spec);
        let (m, sim) = bring_up(&cfg, &so);
        m.home(&[Axis::X, Axis::Y]).unwrap();
        m.eddy_probe_calibrate_start().unwrap();
        paper(&m, &sim);
        let e = m.eddy_probe_calibrate_accept().unwrap_err();
        println!("{name}: {e}");
        assert!(e.to_string().contains(want), "{e}");
        assert!(!cfg.saved_data.exists());
        // Still uncalibrated: homing Z refuses.
        assert!(matches!(m.home(&[Axis::Z]), Err(MachineError::Refused(_))));
        drop(m);
        sim.stop();
    }
}

/// Homing from far with amplitude-high present (`docs/eddy-probe.md`,
/// "Chip error flags"): the simulated coil reports amplitude-high above
/// 8 mm, tolerated as "far" by default: the start reading is far (not an
/// error), the arm accepts it, the approach passes through the far region
/// and triggers on real data; Z is right.
#[test]
fn homing_from_far_with_amplitude_high() {
    let cfg = ender();
    assert_eq!(
        cfg.eddy_probe.as_ref().unwrap().far_status,
        kiseki_proto::EDDY_PROBE_STATUS_AHE
    );
    let (m, sim) = bring_up(&cfg, &opts(BED_Z + 40.0));
    m.home(&[Axis::X, Axis::Y]).unwrap();
    let r = m.eddy_probe_status().unwrap().reading.unwrap().unwrap();
    println!("far: {r}");
    assert!(r.far > 0 && r.errors == 0 && r.samples == 0, "{r}");
    assert_eq!(r.height, Some(MapHeight::AboveRange));
    let rep = m.home(&[Axis::Z]).unwrap();
    assert!(!rep[0].approaches[0].backed_off);
    let err = m.position().toolhead[2].unwrap() - height(&sim);
    assert!(err.abs() < HOME_TOL, "{err}");
    drop(m);
    sim.stop();
}

/// The same with `far-flags` empty (every flag fatal): the far start
/// reading is an error and homing refuses before the approach; nothing
/// moved Z.
#[test]
fn far_flags_none_makes_amplitude_high_fatal() {
    let mut cfg = ender();
    cfg.eddy_probe.as_mut().unwrap().far_status = 0;
    let (m, sim) = bring_up(&cfg, &opts(BED_Z + 40.0));
    m.home(&[Axis::X, Axis::Y]).unwrap();
    let z0 = sim.toolhead()[2];
    let e = m.home(&[Axis::Z]).unwrap_err();
    println!("{e}");
    assert!(e.to_string().contains("error"), "{e}");
    assert_eq!(sim.toolhead()[2], z0);
    assert!(!m.homed()[2]);
    drop(m);
    sim.stop();
}

/// No metal under the coil (wrong `xy-position`, a removed sheet on a
/// non-metal bed, a fallen coil): every reading is far and the eddy probe
/// never triggers. With Z unhomed and `home-max-approach 10` set the
/// approach stops there (one continuous move); homing fails,
/// the machine faults (no automatic retry), Z stays unhomed and a second
/// homing is refused.
#[test]
fn no_metal_under_the_coil_stops_at_the_unhomed_bound_and_faults() {
    let cfg = tight_bound();
    let bound = cfg.eddy_probe.as_ref().unwrap().max_approach.unwrap();
    assert_eq!(bound, 10.0);
    let mut so = opts(BED_Z + 20.0);
    so.eddy_probe_spec = Some(kiseki_sim::SimEddyProbeSpec {
        delta: 0.0,
        ahe_above_mm: f64::NEG_INFINITY,
        ..Default::default()
    });
    let (m, sim) = bring_up(&cfg, &so);
    m.home(&[Axis::X, Axis::Y]).unwrap();
    let z0 = sim.toolhead()[2];
    let e = m.home(&[Axis::Z]).unwrap_err();
    println!("{e}");
    assert!(
        matches!(e, MachineError::Faulted(ref s) if s.contains("did not see the bed") && s.contains("home-max-approach")),
        "{e}"
    );
    assert!(matches!(m.state(), State::Faulted(_)));
    assert!(!m.homed()[2]);
    let ran = z0 - sim.toolhead()[2];
    println!("ran {ran:.3} mm of the {bound:.3} mm bound");
    assert!((ran - bound).abs() < 0.01, "{ran} vs {bound}");
    assert!(height(&sim) > 9.9, "{}", height(&sim));
    let a = sim.motor_steps();
    assert!(m.home(&[Axis::Z]).is_err(), "no retry while faulted");
    m.clock().sleep(Duration::from_millis(100));
    assert_eq!(a, sim.motor_steps());
    drop(m);
    sim.stop();
}

/// The same with a chip that does not flag amplitude-high: valid readings
/// at the free-air frequency (plausible, above the calibrated range) the
/// whole way. The unhomed bound stops it too. The bound limits travel, not
/// contact: a start lower than the bound above the bed would reach the bed
/// (`docs/eddy-probe.md`, "Approach bounds").
#[test]
fn valid_free_air_reading_stops_at_the_unhomed_bound() {
    let cfg = tight_bound();
    let (m, sim) = bring_up(&cfg, &opts(BED_Z + 15.0));
    m.home(&[Axis::X, Axis::Y]).unwrap();
    sim.eddy_probe().unwrap().lock().unwrap().fault = SimEddyProbeFault::NoMetal;
    m.clock().sleep(Duration::from_millis(50));
    let r = m.eddy_probe_status().unwrap().reading.unwrap().unwrap();
    assert!(r.samples > 0 && r.far == 0, "{r}");
    assert_eq!(r.height, Some(MapHeight::AboveRange));
    let e = m.home(&[Axis::Z]).unwrap_err();
    println!("{e}");
    assert!(e.to_string().contains("did not see the bed"), "{e}");
    let h = height(&sim);
    assert!((h - 5.0).abs() < 0.02, "{h}");
    drop(m);
    sim.stop();
}

/// A start reading far outside the calibration (here the coil board's
/// clock runs at 16 MHz while the config says 12 MHz, so every frequency
/// reads 25 % low): refused before anything moves, the hop included.
#[test]
fn implausible_start_reading_is_refused_before_motion() {
    let cfg = ender();
    let mut so = opts(BED_Z + 3.0);
    so.eddy_probe_spec = Some(kiseki_sim::SimEddyProbeSpec {
        external_hz: 16.0e6,
        ..Default::default()
    });
    let (m, sim) = bring_up(&cfg, &so);
    m.home(&[Axis::X, Axis::Y]).unwrap();
    let z0 = sim.toolhead()[2];
    let e = m.home(&[Axis::Z]).unwrap_err();
    println!("{e}");
    assert!(
        matches!(e, MachineError::Homing { ref msg, .. } if msg.contains("plausible")),
        "{e}"
    );
    assert_eq!(sim.toolhead()[2], z0, "nothing moved");
    assert!(!m.homed()[2]);
    drop(m);
    sim.stop();
}

/// A reading frozen inside the calibrated range above the trigger height
/// (stuck chip or stream): the first approach step does not lower it and
/// the approach stops there, well above the bed. (The hop lifts the coil to
/// where this chip reads far, frozen or not: the approach goes back to where
/// it started before the reading can be judged.)
#[test]
fn stuck_in_range_reading_stops_after_one_step() {
    let cfg = ender();
    let (m, sim) = bring_up(&cfg, &opts(BED_Z + 5.0));
    m.home(&[Axis::X, Axis::Y]).unwrap();
    m.clock().sleep(Duration::from_millis(50));
    sim.eddy_probe().unwrap().lock().unwrap().fault = SimEddyProbeFault::Stuck;
    let e = m.home(&[Axis::Z]).unwrap_err();
    println!("{e}");
    assert!(
        matches!(e, MachineError::Faulted(ref s) if s.contains("stuck")),
        "{e}"
    );
    let h = height(&sim);
    assert!((h - 4.0).abs() < 0.02, "one 1 mm step: {h}");
    assert!(!m.homed()[2]);
    drop(m);
    sim.stop();
}

/// Every start that is refused without a hop for a wrong clock is refused
/// with the default one, with nothing moved and X and Y still homed.
#[test]
fn a_wrong_clock_is_refused_before_the_hop() {
    for (hz, starts) in [
        (16.0e6, &[0.0, 1.0, 3.0, 5.0, 7.0][..]),
        (13.0e6, &[0.0, 1.0, 3.0, 5.0, 7.0]),
        (12.3e6, &[5.0, 7.0]),
    ] {
        for &start in starts {
            for all in [true, false] {
                let mut so = opts(BED_Z + start);
                so.eddy_probe_spec = Some(kiseki_sim::SimEddyProbeSpec {
                    external_hz: hz,
                    ..Default::default()
                });
                let (m, sim) = bring_up(&ender(), &so);
                if !all {
                    m.home(&[Axis::X, Axis::Y]).unwrap();
                }
                let steps = sim.motor_steps();
                let axes: &[Axis] = if all { &[] } else { &[Axis::Z] };
                let mut moved = false;
                let e = m.home_moved(axes, &mut moved).unwrap_err();
                assert!(e.to_string().contains("plausible"), "{hz} {start}: {e}");
                assert!(!moved);
                assert_eq!(sim.motor_steps(), steps, "{hz} {start}");
                assert_eq!(m.homed(), [!all, !all, false]);
                drop(m);
                sim.stop();
            }
        }
    }
}

/// The same wrong clock where the coil reads far before the hop and only
/// the homing spot is near enough to show it: refused once Z is back at the
/// height it was found at, which is where a homing without a hop refuses.
#[test]
fn a_wrong_clock_seen_only_at_the_homing_spot_is_refused_at_the_start_height() {
    for cfg in [no_z_hop(ender()), ender()] {
        let mut so = opts(BED_Z + 12.0);
        so.eddy_probe_spec = Some(kiseki_sim::SimEddyProbeSpec {
            external_hz: 16.0e6,
            ..Default::default()
        });
        let (m, sim) = bring_up(&cfg, &so);
        // The bed rises to about 5 mm below the nozzle at the homing spot.
        sim.set_bed_tilt([0.0, 0.0, -0.06]);
        let z0 = sim.toolhead()[2];
        let e = m.home(&[]).unwrap_err();
        println!("{e}");
        assert!(matches!(e, MachineError::Homing { .. }), "{e:?}");
        assert!(e.to_string().contains("plausible"), "{e}");
        let z = sim.toolhead()[2];
        assert!((z - z0).abs() < 0.02, "{z} vs {z0}");
        drop(m);
        sim.stop();
    }
}

/// The fixture with `hop 5` written, which moves at every homing.
fn written_hop() -> kiseki_config::PrinterConfig {
    let mut cfg = ender();
    let h = cfg.axes[2].homing.as_mut().unwrap();
    (h.hop, h.hop_set) = (5.0, true);
    cfg
}

/// The coil at the home corner is over metal that does not move with the bed
/// (a frame, on a printer whose bed moves in Z): its height does not rise
/// with the hop. The first homing homes, with every kind of hop.
#[test]
fn metal_that_does_not_move_at_the_home_corner_does_not_stop_homing() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    for (name, cfg) in [
        ("hop 0", no_z_hop(ender())),
        ("default", ender()),
        ("written", written_hop()),
    ] {
        for metal in [2.0, 4.0] {
            let mut so = opts(BED_Z + 20.0);
            so.start = Some([1.0, 1.0, BED_Z + 20.0]);
            let (m, sim) = bring_up(&cfg, &so);
            let corner = Arc::new(AtomicBool::new(true));
            {
                let p = sim.eddy_probe().unwrap();
                let mut p = p.lock().unwrap();
                let bed = p.height.clone().unwrap();
                let c = corner.clone();
                p.height = Some(Arc::new(move || {
                    if c.load(Ordering::SeqCst) {
                        metal
                    } else {
                        bed()
                    }
                }));
            }
            m.clock().sleep(Duration::from_millis(50));
            let done = AtomicBool::new(false);
            let r = std::thread::scope(|s| {
                let h = m
                    .clock()
                    .spawn_scoped(s, "op", || {
                        let r = m.home(&[]);
                        done.store(true, Ordering::SeqCst);
                        r
                    })
                    .unwrap();
                for _ in 0..60_000 {
                    if done.load(Ordering::SeqCst) {
                        break;
                    }
                    let t = sim.toolhead();
                    corner.store(t[0] < 15.0 && t[1] < 15.0, Ordering::SeqCst);
                    m.clock().sleep(Duration::from_millis(1));
                }
                h.join().unwrap()
            });
            assert!(r.is_ok(), "{name}, metal at {metal}: {r:?}");
            let err = m.position().toolhead[2].unwrap() - height(&sim);
            assert!(err.abs() < HOME_TOL, "{name}, metal at {metal}: {err}");
            drop(m);
            sim.stop();
        }
    }
}

/// Homing in place, where no travel follows the hop: a frozen reading is
/// found by the hop itself.
#[test]
fn a_reading_that_does_not_follow_the_hop_is_refused_in_place() {
    let mut cfg = ender();
    cfg.axes[2].homing.as_mut().unwrap().xy = None;
    for start in [1.6, 2.0, 2.6] {
        let (m, sim) = bring_up(&cfg, &opts(BED_Z + start));
        m.home(&[Axis::X, Axis::Y]).unwrap();
        m.move_to([Some(100.0), Some(100.0), None], 50.0).unwrap();
        m.wait_idle().unwrap();
        m.clock().sleep(Duration::from_millis(50));
        sim.eddy_probe().unwrap().lock().unwrap().fault = SimEddyProbeFault::Stuck;
        let e = m.home(&[Axis::Z]).unwrap_err();
        let up = height(&sim) - start;
        println!("{start}: up {up:.3}: {e}");
        assert!((up - 5.0).abs() < 0.02, "{start}: up {up}");
        assert!(e.to_string().contains("after Z went up"), "{e}");
        drop(m);
        sim.stop();
    }
}

/// A reading frozen before the homing, from anywhere the coil reads a
/// height: never a success, and the nozzle no lower than without a hop. Also
/// at the homings after the first, which hop only with a written `hop`.
#[test]
fn a_frozen_reading_never_homes() {
    for cfg in [no_z_hop(ender()), ender(), written_hop()] {
        for start in [0.5, 1.0, 1.4, 1.6, 1.8, 2.0, 2.2, 2.6, 3.5, 5.0] {
            let (m, sim) = bring_up(&cfg, &opts(BED_Z + start));
            m.home(&[Axis::X, Axis::Y]).unwrap();
            m.clock().sleep(Duration::from_millis(50));
            sim.eddy_probe().unwrap().lock().unwrap().fault = SimEddyProbeFault::Stuck;
            for k in 0..3 {
                let from = height(&sim);
                let e = m.home(&[]).unwrap_err();
                println!("{start} #{k}: {:.3} {e}", height(&sim));
                assert!(!m.homed()[2]);
                assert!(height(&sim) > from.min(start) - 1.02, "{start} #{k}");
                let _ = m.recover();
            }
            drop(m);
            sim.stop();
        }
    }
}

/// The same with Z homed, low enough that the reading showed it before the
/// hop: one step below where Z stood, not down at the approach floor.
#[test]
fn a_reading_frozen_on_a_homed_printer_stops_after_one_step() {
    for cfg in [no_z_hop(ender()), ender()] {
        let (m, sim) = bring_up(&cfg, &opts(BED_Z + 20.0));
        m.home(&[]).unwrap();
        m.move_to([None, None, Some(4.9)], 5.0).unwrap();
        m.wait_idle().unwrap();
        m.clock().sleep(Duration::from_millis(50));
        sim.eddy_probe().unwrap().lock().unwrap().fault = SimEddyProbeFault::Stuck;
        let e = m.home(&[Axis::Z]).unwrap_err();
        assert!(e.to_string().contains("stuck"), "{e}");
        assert!((height(&sim) - 3.9).abs() < 0.03, "{}", height(&sim));
        drop(m);
        sim.stop();
    }
}

/// A healthy probe with the nozzle on or near the bed, all axes unhomed: the
/// reading before the hop, near or below the calibrated range, stops
/// nothing.
#[test]
fn a_healthy_probe_homes_from_on_the_bed() {
    let mut in_place = ender();
    in_place.axes[2].homing.as_mut().unwrap().xy = None;
    for (cfg, axes) in [(ender(), &[][..]), (in_place, &[Axis::Z])] {
        for start in [-0.05, 0.0, 0.1, 0.5, 2.0, 4.0] {
            let mut so = opts(BED_Z + start);
            so.start = Some([100.0, 100.0, BED_Z + start]);
            let (m, sim) = bring_up(&cfg, &so);
            if !axes.is_empty() {
                m.home(&[Axis::X, Axis::Y]).unwrap();
                m.move_to([Some(100.0), Some(100.0), None], 50.0).unwrap();
                m.wait_idle().unwrap();
            }
            m.home(axes).unwrap();
            let err = m.position().toolhead[2].unwrap() - height(&sim);
            assert!(err.abs() < HOME_TOL, "{start}: {err}");
            drop(m);
            sim.stop();
        }
    }
}

/// Home Z from far above; inject `fault` once the nozzle is below `at` mm
/// above the bed (inside the calibrated range); returns the error and the
/// height where it stopped.
fn fault_in_range(fault: SimEddyProbeFault, at: f64) -> (MachineError, f64, f64) {
    fault_in_range_from(fault, at, 20.0)
}

/// As `fault_in_range`, homing from `start` mm above the bed (the start
/// height sets the phase of the approach steps against the freeze point).
fn fault_in_range_from(fault: SimEddyProbeFault, at: f64, start: f64) -> (MachineError, f64, f64) {
    let cfg = no_z_hop(ender());
    let (m, sim) = bring_up(&cfg, &opts(BED_Z + start));
    m.home(&[Axis::X, Axis::Y]).unwrap();
    let p = sim.eddy_probe().unwrap();
    let (r, z_at) = std::thread::scope(|s| {
        let h = m
            .clock()
            .spawn_scoped(s, "op", || m.home(&[Axis::Z]))
            .unwrap();
        let mut z_at = f64::NAN;
        for _ in 0..20_000 {
            if height(&sim) < at {
                z_at = height(&sim);
                p.lock().unwrap().fault = fault;
                break;
            }
            m.clock().sleep(Duration::from_millis(1));
        }
        (h.join().unwrap(), z_at)
    });
    assert!(z_at.is_finite(), "never got below {at} mm");
    let e = r.unwrap_err();
    let stop = height(&sim);
    println!("{fault:?} at {z_at:.3} mm, stopped at {stop:.3} mm: {e}");
    assert!(matches!(m.state(), State::Faulted(_)));
    assert!(!m.homed()[2]);
    drop(m);
    sim.stop();
    (e, z_at, stop)
}

/// Plausible readings, then frozen just above the trigger height: stopped
/// within one more step (never below half the trigger height).
#[test]
fn reading_frozen_mid_approach_stops_above_the_bed() {
    let (e, _, stop) = fault_in_range(SimEddyProbeFault::Stuck, 3.2);
    assert!(e.to_string().contains("stuck"), "{e}");
    let trig = config("ender3-skr-mini-test-fixture.kdl")
        .eddy_probe
        .unwrap()
        .trigger_height;
    assert!(stop > trig / 2.0 - 0.02, "{stop}");
}

/// Review finding 2: a reading that freezes during a step just above the
/// trigger height passes that step's check (the step really moved it),
/// and one more step runs before the check fails. The near-trigger steps
/// (a third of the trigger height) keep the stop at least half the
/// trigger height above the bed for every freeze point in the last steps.
#[test]
fn reading_frozen_just_above_the_trigger_stops_above_half_the_trigger_height() {
    let trig = ender().eddy_probe.unwrap().trigger_height;
    let mut lowest = f64::INFINITY;
    // Dense sweep (delta review): six start heights (the phase of the
    // approach steps) x freeze points every 0.05 mm from 2.75 mm down to
    // the trigger height, found 1.110 mm as the lowest stop where a
    // coarse sweep saw 1.33 mm. The analytic worst case is exactly
    // trig / 2 (docs/eddy-probe.md, "Approach bounds"), less the reading
    // noise, which this noise-free simulator does not have.
    for k in 0..6 {
        // Starts inside the calibrated range (4.35 to 4.9 mm): a far start
        // ends its continuous move at the range entry height, always the
        // same phase.
        let start = 4.9 - f64::from(k) * 0.11;
        for i in 0..14 {
            let at = 2.75 - f64::from(i) * 0.05;
            let (e, z_at, stop) = fault_in_range_from(SimEddyProbeFault::Stuck, at, start);
            if z_at < trig {
                // Past the trigger already: the device stopped it.
                continue;
            }
            assert!(e.to_string().contains("stuck"), "{at}: {e}");
            assert!(
                stop >= trig / 2.0 - 1e-3,
                "start {start:.2}, freeze at {z_at:.3}: stopped at {stop:.3}"
            );
            lowest = lowest.min(stop);
        }
    }
    println!("lowest stop {lowest:.3} mm (trigger {trig} mm)");
    // The bound is tight (no hidden margin): the sweep must come within
    // 0.2 mm of it, else it no longer reaches the worst phase.
    assert!(lowest < trig / 2.0 + 0.2, "sweep too coarse: {lowest:.3}");
}

/// The sequence far move -> entry stop -> checked steps (review ksk-k3gr
/// finding 6): from 30 mm the far move stops at the range entry height,
/// and a reading that freezes during the steps after it (3.0 to 3.5 mm)
/// still stops Z at least half the trigger height above the bed.
#[test]
fn reading_frozen_after_a_far_start_stops_above_half_the_trigger_height() {
    let trig = ender().eddy_probe.unwrap().trigger_height;
    for i in 0..6 {
        let at = 3.5 - f64::from(i) * 0.1;
        let (e, z_at, stop) = fault_in_range_from(SimEddyProbeFault::Stuck, at, 30.0);
        assert!(e.to_string().contains("stuck"), "{at}: {e}");
        assert!(z_at >= trig, "{at}: froze at {z_at:.3}");
        assert!(
            stop >= trig / 2.0 - 1e-3,
            "far start, freeze at {z_at:.3}: stopped at {stop:.3}"
        );
    }
}

/// In range, then every reading far (the coil lifted away, pulled off its
/// mount): stopped at the end of the step. (Injected below the range
/// entry height, where the checked steps run; a coil lifted during the
/// continuous far move is the accepted trade-off of user decision
/// 2026-12-02: `coil_lifted_during_the_far_move_runs_to_the_bound`.)
#[test]
fn coil_lifted_mid_approach_stops() {
    let (e, z_at, stop) = fault_in_range(SimEddyProbeFault::Far, 3.5);
    assert!(e.to_string().contains("then far"), "{e}");
    assert!(z_at - stop < 2.0 + 0.02, "{z_at} -> {stop}");
}

/// The CoreXY 4Z example with the eddy probe on its EBB36 toolhead (CAN),
/// the Z motors on the mainboard.
fn ebb36_probe_text() -> String {
    let t = std::fs::read_to_string(root().join("configs/sim/corexy-4z-ebb36.kdl")).unwrap();
    let a = t.find("    endstop \"tool:Probe.1\"").unwrap();
    let b = a + t[a..].find("    }\n}\n").unwrap() + "    }\n".len();
    format!(
        "{}    endstop eddy-probe=\"eddy\"\n    homing {{ direction \"min\"; speed 5; retract 2; xy-position 150 150; }}\n{}\ni2c-bus \"probe\" scl=\"tool:@PB8\" sda=\"tool:@PB9\"\neddy-probe \"eddy\" bus=\"probe\" {{\n    chip \"ldc1612\"\n    reference-clock \"external\" hz=12_000_000\n}}\nprobing {{ scan-height 2.5; }}\n",
        &t[..a],
        &t[b..]
    )
}

/// The eddy probe on another device than the Z motors (EBB36 toolhead on CAN,
/// Z on the mainboard): the stop goes through the host relay. Homes Z
/// within tolerance on the simulator.
#[test]
fn eddy_probe_on_another_device_than_the_z_motors() {
    let cfg = config_text("eddy-probe-other-device", &ebb36_probe_text());
    let p = cfg.eddy_probe.as_ref().unwrap();
    let zdev: Vec<usize> = cfg
        .steppers
        .iter()
        .filter(|s| crate::common::role_moves(s.drives, Axis::Z))
        .map(|s| s.motor.device)
        .collect();
    assert!(
        zdev.iter().all(|&d| d != p.device),
        "{zdev:?} vs {}",
        p.device
    );
    let (m, sim) = bring_up(&cfg, &opts(BED_Z + 30.0));
    m.home(&[Axis::X, Axis::Y]).unwrap();
    let r = m.home(&[Axis::Z]).unwrap();
    println!("{:?}", r[0].approaches[0]);
    let err = m.position().toolhead[2].unwrap() - height(&sim);
    assert!(err.abs() < HOME_TOL, "{err}");
    let low = sim.eddy_probe().unwrap().lock().unwrap().min_height;
    assert!(low > 1.0, "{low}");
    drop(m);
    sim.stop();
}

/// The Eddy USB case: the eddy probe on a second, motorless RP2040 device
/// (`configs/boards/btt-eddy-usb.board.kdl`, 1 MHz device tick, 10 kHz motion
/// tick, its image's default bus: 100 kHz, internal pull-ups), the Z motor
/// on the mainboard (10 MHz simulated), the trigger reaching Z through the
/// host relay. The two clocks drift apart (+150 / -150 ppm). Cases:
///
/// * modelled links (0.3 ms down, 0.8 ms up): Z homes within tolerance at
///   5 and 3 mm/s, stop latency under 5 ms;
/// * the eddy probe device's up-link 6 ms: the relay is late by that much,
///   latency under 10 ms, Z still within tolerance;
/// * the up-link 40 ms (relay far too late): the mainboard's own
///   keepalive stops Z (the eddy probe device's alives arrive late too) before
///   the relay: latency below the keepalive bound, and the homed Z is
///   still corrected from the trigger tick.
///
/// Also: the coil thermistor reads as a `temperature-sensor`, and the
/// bus runs at the mode the config's bus asks for (run time, ksk-i5di).
fn eddy_usb_config(text: &str) -> String {
    text.replace(
        "eddy-probe \"eddy\" bus=\"probe\" {",
        "device \"eddy-usb\" board=\"btt-eddy-usb\" {\n    link \"usb\" id=\"eddy-usb\"\n}\ntemperature-sensor \"coil\" sensor=\"eddy-usb:TH0\" {\n    sensor-type \"ntc-100k-3950\"\n}\ni2c-bus \"ldc\" from=\"eddy-usb:LDC-I2C-BUS\" {\n    speed-khz 100\n    internal-pull-ups #true\n}\neddy-probe \"eddy\" from=\"eddy-usb:LDC\" bus=\"ldc\" {",
    )
}

/// A probe device whose clock model stays above its own limit
/// (`max-clock-uncertainty-us` of the device, here far below what its link
/// gives): Z homing is refused as a homing error, not a machine fault
/// (hardware session 2026-12-02, ksk-94fx: the Eddy USB's model at 290 to
/// 350 us against 250 us faulted the machine). Nothing was armed and the
/// machine takes the next command. The coil had moved to `xy-position`,
/// so the homing had moved: every axis is unhomed (user decision
/// 2026-12-06). The mainboard keeps the default limit, so its own moves
/// are not refused.
#[test]
fn eddy_probe_device_clock_too_poor_is_a_refusal_not_a_fault() {
    let t = eddy_usb_config(
        &std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
            .unwrap(),
    )
    .replace(
        "    link \"usb\" id=\"eddy-usb\"\n",
        "    link \"usb\" id=\"eddy-usb\"\n    max-clock-uncertainty-us 100\n",
    );
    // Without the hop, after which any failure unhomes X and Y too.
    let cfg = no_z_hop(config_text("eddy-probe-clock-too-poor", &t));
    let p = cfg.eddy_probe.as_ref().unwrap();
    assert_eq!(cfg.devices[p.device].max_clock_uncertainty_us, 100);
    assert_eq!(
        cfg.devices[1 - p.device].max_clock_uncertainty_us,
        kiseki_config::CLOCK_UNCERTAINTY_DEFAULT_US
    );
    let mut so = opts(BED_Z + 15.0);
    // Jitter on the probe device's link (the mainboard's stays clean):
    // its model cannot get under 100 us.
    so.jitter = vec![Duration::ZERO, Duration::from_micros(400)];
    let (m, sim) = bring_up(&cfg, &so);
    m.home(&[Axis::X, Axis::Y]).unwrap();
    let e = m.home(&[Axis::Z]).unwrap_err();
    let msg = e.to_string();
    println!("{msg}");
    assert!(
        matches!(e, kiseki_machine::MachineError::Homing { .. }),
        "{e:?}"
    );
    assert!(
        msg.contains("too poor") && msg.contains("eddy-usb"),
        "{msg}"
    );
    // The move to `xy-position` is a guarded travel (eddy travel guard
    // slice 2) and was refused before anything moved: X/Y stay homed.
    assert_eq!(m.homed(), [true, true, false]);
    // Nothing left armed on either device, no relay route installed.
    assert_eq!(m.leftover_stop_state(), (vec![Some(0), Some(0)], 0));
    // Not faulted: the next command runs.
    m.home(&[Axis::X]).unwrap();
    drop(m);
    sim.stop();
}

/// The same with the default hop: found out before it, so nothing moves and
/// X and Y stay homed.
#[test]
fn a_clock_too_poor_is_refused_before_the_hop() {
    let t = eddy_usb_config(
        &std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
            .unwrap(),
    )
    .replace(
        "    link \"usb\" id=\"eddy-usb\"\n",
        "    link \"usb\" id=\"eddy-usb\"\n    max-clock-uncertainty-us 100\n",
    );
    let cfg = config_text("eddy-probe-clock-before-hop", &t);
    let mut so = opts(BED_Z + 15.0);
    so.jitter = vec![Duration::ZERO, Duration::from_micros(400)];
    let (m, sim) = bring_up(&cfg, &so);
    m.home(&[Axis::X, Axis::Y]).unwrap();
    let steps = sim.motor_steps();
    let mut moved = false;
    let e = m.home_moved(&[Axis::Z], &mut moved).unwrap_err();
    println!("{e}");
    assert!(matches!(e, MachineError::Refused(_)), "{e:?}");
    assert!(e.to_string().contains("too poor"), "{e}");
    assert!(!moved);
    assert_eq!(sim.motor_steps(), steps);
    assert_eq!(m.homed(), [true, true, false]);
    assert_eq!(m.leftover_stop_state(), (vec![Some(0), Some(0)], 0));
    drop(m);
    sim.stop();
}

/// The probe device's clock turns poor after the approach has started:
/// a LATER step is refused (ksk-94fx review finding 3b). The refusal is a
/// homing error, not a fault: Z moved down part of the way; every axis is
/// unhomed (user decision 2026-12-06); the motor's tracked position is
/// where the motor is (a move afterwards goes exactly as far as asked),
/// nothing is left armed on either device and no relay route stays
/// installed.
#[test]
fn eddy_probe_clock_refused_on_a_later_step_leaves_nothing_armed() {
    let t = eddy_usb_config(
        &std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
            .unwrap(),
    )
    .replace(
        "    link \"usb\" id=\"eddy-usb\"\n",
        "    link \"usb\" id=\"eddy-usb\"\n    max-clock-uncertainty-us 100\n",
    )
    // Slow steps: the approach outlives the 1 s model age, so a later
    // step re-syncs (and sees the noise) before it is armed.
    .replace(
        "        speed 5                     // at most the probe's limit (10 mm/s)",
        "        speed 1",
    )
    // A low trigger height: steps of 0.5 mm, enough arms in the
    // calibrated range for the noisy model to show.
    .replace("    home-trigger-height 2 ", "    home-trigger-height 1 ");
    let cfg = no_z_hop(config_text("eddy-probe-clock-later-step", &t));
    let p = cfg.eddy_probe.as_ref().unwrap().device;
    // In range from the start: the approach is checked steps only (a far
    // start is one continuous move, armed once).
    let start = 4.8;
    let (m, sim) = bring_up(&cfg, &opts(BED_Z + start));
    m.home(&[Axis::X, Axis::Y]).unwrap();
    let (jh, ju) = sim.jitter(p).unwrap();
    let (r, noisy_at) = std::thread::scope(|s| {
        let h = m
            .clock()
            .spawn_scoped(s, "op", || m.home(&[Axis::Z]))
            .unwrap();
        let mut at = f64::NAN;
        for _ in 0..20_000 {
            // Once the first step has run, the probe device's link turns
            // noisy: its model cannot stay under 100 us (the clock model's
            // break test drops the quiet samples within a second,
            // ksk-23tv).
            if height(&sim) < start - 0.5 {
                at = height(&sim);
                jh.set(Duration::from_millis(2));
                ju.set(Duration::from_millis(2));
                break;
            }
            m.clock().sleep(Duration::from_millis(1));
        }
        (h.join().unwrap(), at)
    });
    assert!(noisy_at.is_finite(), "the first step never ran: {r:?}");
    let e = r.unwrap_err();
    let msg = e.to_string();
    println!("noisy at {noisy_at:.3} mm: {msg}");
    assert!(matches!(e, MachineError::Homing { .. }), "{e:?}");
    assert!(
        msg.contains("too poor") && msg.contains("eddy-usb"),
        "{msg}"
    );
    let ran: f64 = msg
        .split("Z moved down ")
        .nth(1)
        .and_then(|r| r.split(' ').next())
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(|| panic!("no distance in {msg}"));
    assert!(ran > 0.0, "{msg}");
    assert!(
        (start - height(&sim) - ran).abs() < 0.01,
        "{ran} vs {}",
        height(&sim)
    );
    assert_eq!(m.state(), State::Ready);
    assert_eq!(m.homed(), [false; 3]);
    assert_eq!(m.leftover_stop_state(), (vec![Some(0), Some(0)], 0));
    // The tracked motor position is the real one: a Z force-move goes
    // exactly as far as asked.
    let z0 = height(&sim);
    m.force_move([None, None, Some(1.0)], None).unwrap();
    assert!((height(&sim) - z0 - 1.0).abs() < 0.01, "{}", height(&sim));
    drop(m);
    sim.stop();
}

/// Start heights swept in 10 um steps on a slow up-link: homing from the
/// retract height walks down in steps whose ends fall near the trigger
/// height, so the probe can trigger when a step's motion is almost over.
/// Every start must home. (Hardware session 2026-12-02: 1 of 16 homings
/// faulted with `StopUnconfirmed`; this sweep does NOT reach that case,
/// it guards the ordinary end-of-step triggers. That case, closed by
/// ksk-38qu, is
/// `eddy_probe_trigger_after_the_step_with_the_motors_at_rest_homes`.)
#[test]
fn eddy_probe_trigger_at_the_end_of_an_approach_step_homes() {
    let t = eddy_usb_config(
        &std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
            .unwrap(),
    )
    .replace(
        "        speed 5                     // at most the probe's limit (10 mm/s)",
        "        speed 3",
    );
    // Starts in range, so without the hop.
    let cfg = no_z_hop(config_text("eddy-probe-step-end-trigger", &t));
    let mut bad = Vec::new();
    for i in 0..30 {
        let start = 4.0 + f64::from(i) * 0.023;
        let mut so = opts(BED_Z + start);
        so.drift_ppm = vec![150.0, -150.0];
        so.delay_up = vec![Duration::from_micros(800), Duration::from_millis(3)];
        so.seed = 100 + i as u64;
        let (m, sim) = bring_up(&cfg, &so);
        m.home(&[Axis::X, Axis::Y]).unwrap();
        match m.home(&[Axis::Z]) {
            Ok(_) => {
                let err = m.position().toolhead[2].unwrap() - height(&sim);
                assert!(err.abs() < HOME_TOL, "start {start}: {err}");
            }
            Err(e) => bad.push(format!("start {start:.2}: {e}")),
        }
        drop(m);
        sim.stop();
    }
    assert!(
        bad.is_empty(),
        "{} of 30 failed:\n{}",
        bad.len(),
        bad.join("\n")
    );
}

#[test]
fn eddy_probe_on_an_eddy_probe_only_usb_device() {
    let t = eddy_usb_config(
        &std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
            .unwrap(),
    );
    struct Case {
        speed: f64,
        up_ms: f64,
        max_latency_ms: f64,
    }
    let cases = [
        Case {
            speed: 5.0,
            up_ms: 0.0,
            max_latency_ms: 5.0,
        },
        Case {
            speed: 3.0,
            up_ms: 0.0,
            max_latency_ms: 5.0,
        },
        Case {
            speed: 5.0,
            up_ms: 6.0,
            max_latency_ms: 10.0,
        },
        Case {
            speed: 5.0,
            up_ms: 40.0,
            max_latency_ms: KEEPALIVE_BOUND_MS,
        },
    ];
    for c in cases {
        let text = t.replace(
            "        speed 5                     // at most the probe's limit (10 mm/s)",
            &format!("        speed {}", c.speed),
        );
        let cfg = config_text(
            &format!("eddy-probe-only-usb-device-{}-{}", c.speed, c.up_ms),
            &text,
        );
        let p = cfg.eddy_probe.as_ref().unwrap();
        assert_eq!(cfg.devices[p.device].name, "eddy-usb");
        assert!(
            cfg.steppers
                .iter()
                .filter(|s| crate::common::role_moves(s.drives, Axis::Z))
                .all(|s| s.motor.device != p.device)
        );
        let mut so = opts(BED_Z + 15.0);
        so.drift_ppm = vec![150.0, -150.0];
        if c.up_ms > 0.0 {
            so.delay_up = vec![
                Duration::from_micros(800),
                Duration::from_micros((c.up_ms * 1000.0) as u64),
            ];
        }
        let (m, sim) = bring_up(&cfg, &so);
        m.home(&[Axis::X, Axis::Y]).unwrap();
        let r = m.home(&[Axis::Z]).unwrap();
        let a = &r[0].approaches[0];
        let lat = a.stop_latency.unwrap() * 1e3;
        let err = m.position().toolhead[2].unwrap() - height(&sim);
        println!(
            "speed {} mm/s, up-link {} ms: stop latency {lat:.2} ms, overshoot {:.4} mm, Z error {:.2} um",
            c.speed,
            c.up_ms,
            a.overshoot,
            err * 1e3
        );
        assert!(lat < c.max_latency_ms, "latency {lat} ms");
        if c.up_ms >= 40.0 {
            // The relay cannot arrive before the up-link delay: the stop
            // came from the mainboard's own keepalive.
            assert!(lat < c.up_ms, "latency {lat} ms: not the keepalive");
        }
        // Overshoot is the distance travelled during the latency.
        assert!(
            a.overshoot <= c.speed * c.max_latency_ms * 1e-3 + 1e-3,
            "overshoot {}",
            a.overshoot
        );
        assert!(err.abs() < HOME_TOL, "{err}");
        drop(m);
        sim.stop();
    }
    // The coil board's thermistor (GPIO26, ADC0) reads as a temperature
    // sensor on the motorless device: room temperature in the simulator.
    {
        let cfg = config_text("eddy-probe-only-usb-device-coil", &t);
        let (m, sim) = bring_up(&cfg, &opts(BED_Z + 15.0));
        m.clock().sleep(Duration::from_secs(3));
        let coil = m.sensors().into_iter().find(|s| s.name == "coil").unwrap();
        println!("coil thermistor: {:?}", coil.temp);
        assert!((coil.temp.unwrap() - 22.0).abs() < 1.5, "{coil:?}");
        drop(m);
        sim.stop();
    }
    // The same image at the board file's 400 kHz, external pull-ups (the
    // override removed): configured, and the simulated firmware drives the
    // bus at that mode; with the override, at 100 kHz, internal.
    let fast = t.replace("    speed-khz 100\n    internal-pull-ups #true\n", "");
    assert_ne!(fast, t);
    for (name, text, want) in [
        (
            "eddy-probe-only-usb-device-fast",
            &fast,
            kiseki_proto::EddyProbeBusMode::DEFAULT,
        ),
        (
            "eddy-probe-only-usb-device-slow",
            &t,
            kiseki_proto::EddyProbeBusMode {
                khz: 100,
                internal_pull_ups: true,
            },
        ),
    ] {
        let cfg = config_text(name, text);
        let (m, sim) = bring_up(&cfg, &opts(BED_Z + 15.0));
        let st = m.eddy_probe_status().unwrap();
        assert!(st.ready.is_ok(), "{name}: {:?}", st.ready);
        assert_eq!(
            sim.eddy_probe().unwrap().lock().unwrap().bus_mode(),
            want,
            "{name}"
        );
        drop(m);
        sim.stop();
    }
}

/// The homed approach's floor bound at microstep scale (review finding 5
/// of ksk-hmok; less than one Z microstep left counts as none, ksk-k5sd):
/// Z homed, every reading far, the known Z placed just above the approach
/// floor. Less than a microstep above it: the approach does not start (a
/// homing error, no Z step). More: it runs down to the floor and faults
/// with the floor message. Never a success, and never below the floor by
/// more than half a microstep (a move ends on the microstep nearest its
/// target: 1.25 µm here, with the floor at least 0.3 mm above the bed).
#[test]
fn homed_approach_just_above_the_floor_never_steps_below_it() {
    for above in [0.4, 1.6, 3.5] {
        // The hop would lift it away from the floor first.
        let cfg = no_z_hop(ender());
        let (m, sim) = bring_up(&cfg, &opts(BED_Z + 20.0));
        m.home(&[Axis::X, Axis::Y, Axis::Z]).unwrap();
        let trig = cfg.eddy_probe.as_ref().unwrap().trigger_height;
        let floor = kiseki_machine::eddy_probe::homed_approach_floor(trig);
        let us = 1.0 / spm(&cfg, Axis::Z);
        let home = cfg.axis(Axis::Z).homing.clone().unwrap().xy.unwrap();
        let off = cfg.probe_xy_offset();
        m.move_to(
            [
                Some(home.0 - off.0),
                Some(home.1 - off.1),
                Some(floor + above * us),
            ],
            5.0,
        )
        .unwrap();
        // The known Z lies on whole microsteps of the homed frame.
        let left = m.position().toolhead[2].unwrap() - floor;
        sim.eddy_probe().unwrap().lock().unwrap().spec.ahe_above_mm = f64::NEG_INFINITY;
        let (h0, steps0) = (height(&sim), sim.motor_steps());
        let e = m.home(&[Axis::Z]).unwrap_err();
        let down = h0 - height(&sim);
        println!(
            "{above} us above (left {:.2} us): {e}; down {down:.5} mm",
            left / us
        );
        assert!(!m.homed()[2]);
        // Never below the floor of the known Z by more than half a
        // microstep (1 nm of float slack).
        assert!(
            down <= left.max(0.0) + us / 2.0 + 1e-6,
            "down {down}, {left} left"
        );
        if left < us {
            assert!(
                matches!(e, MachineError::Homing { ref msg, .. } if msg.contains("is at or below the approach floor")),
                "{e:?}"
            );
            assert_eq!(sim.motor_steps(), steps0, "a motor stepped");
        } else {
            assert!(
                matches!(e, MachineError::Faulted(ref s) if s.contains("did not trigger before the approach floor")),
                "{e:?}"
            );
            assert!(down > 0.0);
        }
        drop(m);
        sim.stop();
    }
}

/// Z homed, then the eddy probe reads "far" all the way down (too much drive
/// current, another sheet, a hot bed, a moved coil): the re-home is bounded
/// by the known Z (never below trigger - 1.5 mm, at least 0.3 mm), so it
/// stops above the bed and faults with the reason, Z unhomed.
#[test]
fn homed_rehome_with_an_eddy_probe_always_far_stops_above_the_bed() {
    let cfg = ender();
    let (m, sim) = bring_up(&cfg, &opts(BED_Z + 20.0));
    m.home(&[Axis::X, Axis::Y, Axis::Z]).unwrap();
    assert!(m.homed()[2]);
    // A normal homed re-home still succeeds.
    m.move_to([None, None, Some(15.0)], 5.0).unwrap();
    m.home(&[Axis::Z]).unwrap();
    let err = m.position().toolhead[2].unwrap() - height(&sim);
    assert!(err.abs() < HOME_TOL, "{err}");
    // Now every reading is far.
    sim.eddy_probe().unwrap().lock().unwrap().spec.ahe_above_mm = f64::NEG_INFINITY;
    let e = m.home(&[Axis::Z]).unwrap_err();
    println!("{e}");
    assert!(
        matches!(e, MachineError::Faulted(ref s) if s.contains("approach floor") && s.contains("known Z is wrong") && s.contains("unhomed")),
        "{e}"
    );
    assert!(matches!(m.state(), State::Faulted(_)));
    assert!(!m.homed()[2]);
    let trig = cfg.eddy_probe.as_ref().unwrap().trigger_height;
    let floor = kiseki_machine::eddy_probe::homed_approach_floor(trig);
    assert!(
        (floor - 0.5).abs() < 1e-9,
        "Ender trigger 2 mm: floor 0.5 mm"
    );
    let h = height(&sim);
    println!("stopped {h:.3} mm above the bed (floor {floor})");
    assert!(h > floor - 0.02 && h < floor + 0.05, "{h}");
    drop(m);
    sim.stop();
}

/// A nonzero coil offset: the nozzle goes to `xy-position - offset` for
/// homing (`offset` = coil minus nozzle), so the coil is over the point.
#[test]
fn homing_moves_the_coil_not_the_nozzle_to_the_xy_position() {
    let mut cfg = ender();
    cfg.eddy_probe.as_mut().unwrap().offset = (-30.0, 12.0);
    let (px, py) = cfg.axis(Axis::Z).homing.as_ref().unwrap().xy.unwrap();
    let (m, sim) = bring_up(&cfg, &opts(BED_Z + 20.0));
    m.home(&[Axis::X, Axis::Y, Axis::Z]).unwrap();
    let t = sim.toolhead();
    assert!((t[0] - (px + 30.0)).abs() < 1e-3, "nozzle X {}", t[0]);
    assert!((t[1] - (py - 12.0)).abs() < 1e-3, "nozzle Y {}", t[1]);
    drop(m);
    sim.stop();
}

/// Review finding 6: the config believes Z steps 2.5x shorter than they
/// are (a wrong `rotation-distance`). Once the reading is in range, the
/// next step falls 2.5x what was commanded and the approach stops with a
/// fault naming the rotation distance, above the bed. (Much longer
/// steps jump from out of range to past the trigger height in one step:
/// the device trigger then stops Z and homing is right, but every
/// unhomed millimetre bound is off by that factor: rotation distance is
/// a precondition, test 191.)
#[test]
fn steps_longer_than_believed_stop_the_approach() {
    let real = no_z_hop(ender());
    let mut wrong = real.clone();
    for s in wrong
        .steppers
        .iter_mut()
        .filter(|s| s.drives == kiseki_config::Drives::Axis(kiseki_config::Role::Z))
    {
        s.rotation_distance /= 2.5;
    }
    // Starts in range (a far start is one continuous move to the
    // trigger, which the device ends at the right height). Real steps of
    // 2.5 mm: readings at 4.8, then 2.3.
    let so = opts(BED_Z + 4.8);
    let (sim, links) = SimPrinter::spawn(&real, &so).unwrap();
    let m = Machine::start(wrong, links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    m.home(&[Axis::X, Axis::Y]).unwrap();
    let e = m.home(&[Axis::Z]).unwrap_err();
    println!("{e}; stopped {:.3} mm above the bed", height(&sim));
    assert!(e.to_string().contains("rotation-distance"), "{e}");
    assert!(height(&sim) > 1.0, "{}", height(&sim));
    drop(m);
    sim.stop();
}

/// User decision 2026-12-02 (ksk-i5di): the bus clock and pull-ups reach
/// the device with the eddy probe configuration and are applied at run
/// time: one image (built for the bus pins only) configures at 400 kHz
/// with external pull-ups and at 100 kHz with internal ones, and the
/// simulated firmware drives the bus at the mode the config asked for.
#[test]
fn bus_clock_and_pull_ups_are_applied_at_run_time() {
    let text =
        std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
            .unwrap();
    let slow = text.replace(
        "    speed-khz 400             // the default: fast mode",
        "    speed-khz 100\n    internal-pull-ups #true",
    );
    assert_ne!(slow, text);
    let pins = kiseki_proto::EddyProbeBus::Pins {
        scl: 0x18,
        sda: 0x19,
    };
    let slow_mode = kiseki_proto::EddyProbeBusMode {
        khz: 100,
        internal_pull_ups: true,
    };
    for (name, cfg_text, want) in [
        ("bus-slow", &slow, slow_mode),
        ("bus-fast", &text, kiseki_proto::EddyProbeBusMode::DEFAULT),
    ] {
        let cfg = config_text(name, cfg_text);
        let mut so = opts(BED_Z + 20.0);
        so.eddy_probe_spec = Some(kiseki_sim::SimEddyProbeSpec {
            bus: Some(pins),
            ..Default::default()
        });
        let (m, sim) = bring_up(&cfg, &so);
        let st = m.eddy_probe_status().unwrap();
        assert!(st.ready.is_ok(), "{name}: {:?}", st.ready);
        let chip = sim.eddy_probe().unwrap();
        assert_eq!(chip.lock().unwrap().bus_mode(), want, "{name}");
        drop(m);
        sim.stop();
    }
}

/// User decision 2026-12-02 (daemon calibration, decision 4): X/Y motion
/// is refused while a session is open (accept sweeps at the current X/Y);
/// Z-only and refused operations move nothing. Decision 6: releasing the
/// motors (disable) closes the session. The sweep reports every point.
#[test]
fn session_refuses_xy_motion_and_disable_closes_it() {
    let cfg = uncalibrated("xy-refused");
    let (m, sim) = bring_up(&cfg, &opts(12.0));
    m.home(&[Axis::X, Axis::Y]).unwrap();
    assert_eq!(m.eddy_probe_session().unwrap().session, None);
    m.eddy_probe_calibrate_start().unwrap();
    let s = m.eddy_probe_session().unwrap();
    assert_eq!(s.session, Some(false));
    let before = sim.motor_steps();
    let xy = |e: MachineError| {
        assert!(
            matches!(e, MachineError::Refused(ref s) if s.contains("X/Y must stay")),
            "{e}"
        )
    };
    xy(m.move_to([Some(10.0), None, None], 50.0).unwrap_err());
    xy(m.queue_move([None, Some(10.0), None], None, 50.0)
        .unwrap_err());
    xy(m.home(&[Axis::X]).unwrap_err());
    xy(m.home(&[]).unwrap_err());
    xy(m.bed_mesh_calibrate(&mut |_| {}).unwrap_err());
    assert_eq!(sim.motor_steps(), before);
    // The same X/Y is not a move.
    let p = m.position().toolhead;
    let e = m.move_to([p[0], p[1], None], 50.0);
    assert!(e.is_ok(), "{e:?}");
    // Disable releases the motors and ends the session.
    m.disable().unwrap();
    assert_eq!(m.eddy_probe_session().unwrap().session, None);
    m.enable().unwrap();
    m.home(&[Axis::X, Axis::Y]).unwrap();
    // Progress callback: one event per sampled point, in order.
    m.eddy_probe_calibrate_start().unwrap();
    paper(&m, &sim);
    let mut ev: Vec<SweepEvent> = Vec::new();
    let rep = m
        .eddy_probe_calibrate_accept_with(&mut |e| ev.push(*e))
        .unwrap();
    assert_eq!(ev.len(), rep.map.points.len());
    assert!(
        ev.iter()
            .enumerate()
            .all(|(i, e)| e.index == i + 1 && e.total == ev.len())
    );
    assert_eq!(ev.last().unwrap().z, 0.0);
    assert!(m.eddy_probe_session().unwrap().session.is_none());
    drop(m);
    sim.stop();
}

/// Homes Z on the Eddy USB config and, at the first approach step end
/// within 1 mm above the trigger height, raises the bed `delay` after the
/// motion stopped so the stationary coil crosses the trigger height: the
/// eddy probe triggers with every motor already at rest. Returns the
/// homing result, the true height afterwards and the trigger height.
fn trigger_after_step_end(delay: Duration) -> (Result<Vec<HomingReport>, MachineError>, f64, f64) {
    let t = eddy_usb_config(
        &std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
            .unwrap(),
    );
    let cfg = config_text("eddy-probe-at-rest-trigger", &t);
    let trig = cfg.eddy_probe.as_ref().unwrap().trigger_height;
    let (m, sim) = bring_up(&cfg, &opts(BED_Z + 8.0));
    m.home(&[Axis::X, Axis::Y]).unwrap();
    let r = std::thread::scope(|s| {
        let h = m
            .clock()
            .spawn_scoped(s, "op", || m.home(&[Axis::Z]))
            .unwrap();
        let step = Duration::from_micros(100);
        let mut last = height(&sim);
        let mut still = Duration::ZERO;
        let mut moved = false;
        for _ in 0..200_000 {
            m.clock().sleep(step);
            let g = height(&sim);
            if g != last {
                moved = true;
                still = Duration::ZERO;
                last = g;
                continue;
            }
            still += step;
            if moved && still >= Duration::from_millis(15) {
                moved = false;
                if g >= trig && g < trig + 1.0 {
                    // The mainboard's replies slow (10 ms): its disarm
                    // reply then keeps the eddy device armed that long
                    // after the mainboard itself was disarmed.
                    let up = sim.delay(0).unwrap().1.clone();
                    up.set(Duration::from_millis(10));
                    m.clock().sleep(delay);
                    // The coil 20 um below the trigger height.
                    sim.set_bed_tilt([-(g - trig + 0.02), 0.0, 0.0]);
                    break;
                }
            }
        }
        h.join().unwrap()
    });
    let gap = sim.bed_gap().unwrap() - BED_Z;
    drop(m);
    sim.stop();
    (r, gap, trig)
}

/// The hardware event of 2026-12-02 (ksk-94fx review finding 3a): the
/// eddy probe triggers after the approach step's wait has ended, while the
/// devices are being disarmed (the mainboard's replies slowed to 10 ms
/// widen that window). When the mainboard was disarmed first, the relayed
/// stop found nothing armed there and the step reported
/// `StopUnconfirmed([0])` (taken as the end of the approach by the at-rest
/// branch, with a note); delays of 45 to 54 ms gave that case on this
/// simulator. ksk-38qu disarms the eddy device first, so that gap is gone:
/// over the same delays the approach ends by an ordinary trigger or the
/// stationary reading, never `StopUnconfirmed`, and Z homes at the true
/// height. The at-rest branch stays for a stop that is lost on its way;
/// its predicate is covered by `at_rest_tests` in `src/eddy_probe.rs`.
#[test]
fn eddy_probe_trigger_after_the_step_with_the_motors_at_rest_homes() {
    for ms in [40, 45, 50, 54, 60] {
        let (r, gap, trig) = trigger_after_step_end(Duration::from_millis(ms));
        let r = r.unwrap_or_else(|e| panic!("{ms} ms: {e}"));
        println!("{ms} ms: notes {:?}", r[0].notes);
        assert!(
            !r[0].notes.iter().any(|n| n.contains("StopUnconfirmed")),
            "{ms} ms: {:?}",
            r[0].notes
        );
        // The coil was put 20 um below the trigger height: Z homed there.
        let m = r[0].eddy_probe.as_ref().unwrap();
        let Some(MapHeight::Height(h)) = m.height else {
            panic!("{ms} ms: {m:?}")
        };
        assert!(
            (h - (trig - 0.02)).abs() < HOME_TOL,
            "{ms} ms: {h} vs {trig}"
        );
        assert!(gap > trig, "{ms} ms: retracted after homing: {gap}");
    }
}

/// ksk-k3gr (user decision 2026-12-02): Z homes from 200 mm above the bed
/// with Z unhomed. The far part is one continuous triggered move at the
/// homing speed (5 mm/s, about 40 s), stopped by the device at the range
/// entry height; then the checked steps. `cfg_text` is the printer;
/// returns the simulated time of the Z homing.
fn home_from_200(name: &str, cfg_text: &str, drift: Vec<f64>) -> Duration {
    let cfg = config_text(name, cfg_text);
    // 200 mm with the hop.
    let mut so = opts(BED_Z + 195.0);
    so.drift_ppm = drift;
    let (m, sim) = bring_up(&cfg, &so);
    m.home(&[Axis::X, Axis::Y]).unwrap();
    let t0 = m.clock().now();
    let r = m.home(&[Axis::Z]).unwrap();
    let took = m.clock().now() - t0;
    let a = &r[0].approaches[0];
    let err = m.position().toolhead[2].unwrap() - height(&sim);
    println!(
        "{name}: homed Z from 200 mm in {took:?} (simulated), travel {:.2} mm, stop latency {:?}, Z error {:.2} um",
        a.travel,
        a.stop_latency,
        err * 1e3
    );
    assert!(err.abs() < HOME_TOL, "{err}");
    assert!((a.travel - 198.0).abs() < 1.0, "{}", a.travel);
    // Continuous: 198 mm at 5 mm/s is 39.6 s, after the move to the
    // `xy-position` at the X/Y homing speed (a few seconds); 1 mm steps with a
    // reading between them would take far longer.
    assert!(took < Duration::from_secs(50), "{took:?}");
    let low = sim.eddy_probe().unwrap().lock().unwrap().min_height;
    assert!(low > 1.0, "{low}");
    assert!(matches!(m.state(), State::Ready), "{:?}", m.state());
    drop(m);
    sim.stop();
    took
}

/// Single device: the probe on the mainboard with the Z motor.
#[test]
fn home_from_200_mm_on_one_device() {
    let t =
        std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
            .unwrap();
    home_from_200("eddy-probe-200-one-device", &t, vec![]);
}

/// The Eddy USB case: the probe on a second, motorless device; the stop
/// goes through the host relay, and every device stays alive over the
/// 40 s move (host alives, relay keepalive), with drifting clocks.
#[test]
fn home_from_200_mm_with_the_probe_on_a_motorless_usb_device() {
    let t = eddy_usb_config(
        &std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
            .unwrap(),
    );
    home_from_200("eddy-probe-200-usb", &t, vec![150.0, -150.0]);
}

/// The probe on a CAN toolhead (EBB36), the four Z motors on the
/// mainboard: the far move from 200 mm with the stop relayed from a CAN
/// device (review ksk-k3gr item 6; no example has a Z motor on CAN).
#[test]
fn home_from_200_mm_with_the_probe_on_a_can_toolhead() {
    home_from_200("eddy-probe-200-can", &ebb36_probe_text(), vec![]);
}

/// Exactly 1600 microsteps per mm on Z (64 microsteps on the T8 lead
/// screw): the 200 mm far move fits the queues and homes (review ksk-k3gr
/// item 6).
#[test]
fn home_from_200_mm_at_1600_steps_per_mm() {
    let t =
        std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
            .unwrap();
    // The Z stepper's `rotation-distance 8` line carries a comment; the
    // 16 microsteps follow it.
    let z_at = t.find("stepper \"stepper-z\"").expect("the Z stepper");
    let (head, tail) = t.split_at(z_at);
    let tail = tail.replacen("microsteps 16", "microsteps 64", 1);
    assert_ne!(tail, &t[z_at..], "the Z microsteps line is not found");
    let t = format!("{head}{tail}");
    let cfg = config_text("eddy-probe-200-1600", &t);
    let z = cfg
        .steppers
        .iter()
        .find(|s| crate::common::role_moves(s.drives, Axis::Z))
        .unwrap();
    assert!(
        (z.steps_per_mm() - 1600.0).abs() < 1e-9,
        "{}",
        z.steps_per_mm()
    );
    home_from_200("eddy-probe-200-1600", &t, vec![]);
}

/// No metal under the coil with the default bound: the continuous move
/// runs the whole Z travel plus the margin (254 mm on the Ender 3) and
/// the machine faults naming the Z travel. This is the accepted
/// trade-off of user decision 2026-12-02: nothing by distance stops a
/// probe that never sees the bed (the simulated nozzle ends below the bed).
#[test]
fn trigger_never_comes_ends_at_the_z_travel_and_faults() {
    let cfg = ender();
    assert_eq!(cfg.eddy_probe.as_ref().unwrap().max_approach, None);
    let mut so = opts(BED_Z + 30.0);
    so.eddy_probe_spec = Some(kiseki_sim::SimEddyProbeSpec {
        delta: 0.0,
        ahe_above_mm: f64::NEG_INFINITY,
        ..Default::default()
    });
    let (m, sim) = bring_up(&cfg, &so);
    m.home(&[Axis::X, Axis::Y]).unwrap();
    let z0 = sim.toolhead()[2];
    let e = m.home(&[Axis::Z]).unwrap_err();
    println!("{e}");
    assert!(
        matches!(e, MachineError::Faulted(ref s) if s.contains("did not see the bed") && s.contains("the Z travel")),
        "{e}"
    );
    let ran = z0 - sim.toolhead()[2];
    assert!((ran - 254.0).abs() < 0.01, "{ran}");
    assert!(!m.homed()[2]);
    drop(m);
    sim.stop();
}

/// A coil lifted (every reading far) during the continuous far move:
/// the device never sees the entry height and the move runs to the bound
/// (the accepted trade-off; contrast `coil_lifted_mid_approach_stops`).
#[test]
fn coil_lifted_during_the_far_move_runs_to_the_bound() {
    let (e, z_at, stop) = fault_in_range_from(SimEddyProbeFault::Far, 15.0, 30.0);
    assert!(e.to_string().contains("did not see the bed"), "{e}");
    assert!(z_at - stop > 200.0, "{z_at} -> {stop}");
}

/// Far start, then in range: the far move stops at the range entry
/// height (about 4 mm here), the checked steps follow, Z homes; a second
/// `home z` right after works from where Z is (no "raise Z first").
#[test]
fn far_start_then_in_range_steps_and_rehome_works() {
    let cfg = ender();
    let (m, sim) = bring_up(&cfg, &opts(BED_Z + 25.0));
    m.home(&[Axis::X, Axis::Y]).unwrap();
    let p = sim.eddy_probe().unwrap();
    let mut path = Vec::new();
    std::thread::scope(|s| {
        let h = m
            .clock()
            .spawn_scoped(s, "op", || m.home(&[Axis::Z]))
            .unwrap();
        for _ in 0..3_000 {
            path.push(height(&sim));
            m.clock().sleep(Duration::from_millis(5));
        }
        h.join().unwrap().unwrap();
    });
    // The far move does not pause between 20 mm and the entry height
    // (4 mm): every 5 ms sample there is lower than the one before.
    let band: Vec<f64> = path
        .iter()
        .copied()
        .skip_while(|&z| z > 20.0)
        .take_while(|&z| z > 4.3)
        .collect();
    assert!(band.len() > 100, "{}", band.len());
    assert!(
        band.windows(2).all(|w| w[1] < w[0]),
        "paused above the entry height"
    );
    let err = m.position().toolhead[2].unwrap() - height(&sim);
    assert!(err.abs() < HOME_TOL, "{err}");
    let low = p.lock().unwrap().min_height;
    assert!(low > 1.0, "{low}");
    // Again, Z homed now: the homed floor applies and the approach works.
    m.home(&[Axis::Z]).unwrap();
    let err = m.position().toolhead[2].unwrap() - height(&sim);
    assert!(err.abs() < HOME_TOL, "{err}");
    drop(m);
    sim.stop();
}

/// Start in range (3.5 to 4.8 mm: below the entry height, above the lift
/// threshold): only the checked steps run, Z homes.
#[test]
fn start_in_range_homes_with_steps() {
    let cfg = no_z_hop(ender());
    for start in [3.5, 4.8] {
        let (m, sim) = bring_up(&cfg, &opts(BED_Z + start));
        m.home(&[Axis::X, Axis::Y]).unwrap();
        let r = m.home(&[Axis::Z]).unwrap();
        assert!(!r[0].approaches[0].backed_off);
        let err = m.position().toolhead[2].unwrap() - height(&sim);
        assert!(err.abs() < HOME_TOL, "{start}: {err}");
        drop(m);
        sim.stop();
    }
}

/// The probe device goes silent (its up-link delayed by 5 s) during the
/// continuous far move: the motor device stops Z on its own keepalive
/// (the relay's alives stop) within the keepalive bound, and the machine
/// faults; Z does not run on toward the bed.
#[test]
fn probe_device_lost_mid_far_move_stops_the_motor_device() {
    let t = eddy_usb_config(
        &std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
            .unwrap(),
    );
    let cfg = config_text("eddy-probe-200-usb-lost", &t);
    let pdev = cfg.eddy_probe.as_ref().unwrap().device;
    let (m, sim) = bring_up(&cfg, &opts(BED_Z + 100.0));
    m.home(&[Axis::X, Axis::Y]).unwrap();
    let (_down, up) = sim.delay(pdev).expect("delay handles on the probe device");
    let (r, z_at) = std::thread::scope(|s| {
        let h = m
            .clock()
            .spawn_scoped(s, "op", || m.home(&[Axis::Z]))
            .unwrap();
        let mut z_at = f64::NAN;
        for _ in 0..60_000 {
            if height(&sim) < 60.0 {
                z_at = height(&sim);
                up.set(Duration::from_secs(5));
                break;
            }
            m.clock().sleep(Duration::from_millis(1));
        }
        (h.join().unwrap(), z_at)
    });
    assert!(z_at.is_finite());
    let e = r.unwrap_err();
    let stop = height(&sim);
    println!("probe link lost at {z_at:.3} mm, Z stopped at {stop:.3} mm: {e}");
    // 5 mm/s for the keepalive bound plus a 1 ms polling step.
    assert!(
        z_at - stop < 5.0 * (KEEPALIVE_BOUND_MS + 1.0) * 1e-3 + 0.01,
        "{z_at} -> {stop}"
    );
    assert!(!m.homed()[2]);
    drop(m);
    sim.stop();
}

/// User decision 2026-12-02: `xy-position` is optional; without it Z
/// homes in place (no X/Y move) when the coil (toolhead plus `offset`)
/// is inside the X/Y limits, and is refused otherwise (nothing moved, no
/// fault); X and Y must be homed. With `xy-position` the coil still goes
/// there first.
#[test]
fn home_z_in_place_never_moves_x_or_y() {
    let mut cfg = ender();
    cfg.bed_mesh = None;
    cfg.axes[2].homing.as_mut().unwrap().xy = None;
    // A coil offset, so the check must use it: coil = nozzle + (-40, -10).
    cfg.eddy_probe.as_mut().unwrap().offset = (-40.0, -10.0);
    let (m, sim) = bring_up(&cfg, &opts(BED_Z + 30.0));
    // X/Y unhomed: refused before anything moves.
    let s0 = sim.motor_steps();
    let e = m.home(&[Axis::Z]).unwrap_err();
    assert!(
        matches!(e, MachineError::Refused(ref s) if s.contains("home X and Y first")),
        "{e}"
    );
    assert_eq!(s0, sim.motor_steps());
    m.home(&[Axis::X, Axis::Y]).unwrap();
    // Coil outside: nozzle X20 -> coil X-20, below X 0. Refused, nothing
    // moved, not faulted, the next command runs.
    m.move_to([Some(20.0), Some(150.0), None], 3000.0).unwrap();
    m.wait_idle().unwrap();
    let s1 = sim.motor_steps();
    let e = m.home(&[Axis::Z]).unwrap_err();
    println!("{e}");
    assert!(
        matches!(e, MachineError::Refused(ref s) if s.contains("X-20.00") && s.contains("outside the X/Y limits") && s.contains("xy-position")),
        "{e}"
    );
    assert_eq!(s1, sim.motor_steps());
    assert_eq!(m.state(), State::Ready);
    assert!(!m.homed()[2]);
    // Coil inside: X and Y bit-exact unchanged, Z homed.
    m.move_to([Some(140.0), Some(150.0), None], 3000.0).unwrap();
    m.wait_idle().unwrap();
    let before = sim.toolhead();
    let steps = sim.motor_steps();
    m.home(&[Axis::Z]).unwrap();
    let after = sim.toolhead();
    let steps2 = sim.motor_steps();
    assert_eq!(before[0], after[0]);
    assert_eq!(before[1], after[1]);
    assert_eq!(steps[0], steps2[0]);
    assert_eq!(steps[1], steps2[1]);
    let err = m.position().toolhead[2].unwrap() - height(&sim);
    assert!(err.abs() < HOME_TOL, "{err}");
    drop(m);
    sim.stop();
    // With `xy-position` (the example): the coil goes to 117.5, 117.5.
    let cfg = ender();
    let (m, sim) = bring_up(&cfg, &opts(BED_Z + 30.0));
    m.home(&[Axis::X, Axis::Y]).unwrap();
    m.home(&[Axis::Z]).unwrap();
    let p = cfg.eddy_probe.as_ref().unwrap();
    let t = sim.toolhead();
    assert!((t[0] - (117.5 - p.offset.0)).abs() < 0.01, "{t:?}");
    assert!((t[1] - (117.5 - p.offset.1)).abs() < 0.01, "{t:?}");
    drop(m);
    sim.stop();
}

/// Homing in place after X/Y homing (review ksk-k3gr finding 2): at the
/// X/Y home corner the coil (offset -40, -10) is outside the limits, so a
/// plain `home` (all axes) fails at Z with a message that says to move
/// first (X and Y had homed, so every axis is unhomed again: user
/// decision 2026-12-06), `home z` alone refuses with nothing moved; after
/// a move `home z` works. The automatic move will come with pre-home
/// commands (bean ksk-omuz).
#[test]
fn home_z_in_place_at_the_home_corner_refuses_until_moved() {
    let mut cfg = ender();
    cfg.bed_mesh = None;
    cfg.axes[2].homing.as_mut().unwrap().xy = None;
    cfg.eddy_probe.as_mut().unwrap().offset = (-40.0, -10.0);
    let (m, sim) = bring_up(&cfg, &opts(BED_Z + 30.0));
    let text = |s: &str| {
        s.contains("outside the X/Y limits")
            && s.contains("move the toolhead so the coil is over the bed first")
            && s.contains("`G1 X")
            && s.contains("xy-position")
    };
    // `home` with every axis: X and Y home, then Z fails at the corner,
    // after X and Y moved: a homing error, every axis unhomed.
    let e = m.home(&[Axis::X, Axis::Y, Axis::Z]).unwrap_err();
    // The advice works with X and Y unhomed again: home them first, then
    // move, then `G28 Z` (not a `G1` alone, which would be refused).
    assert!(
        matches!(&e, MachineError::Homing { axis: Axis::Z, msg }
            if msg.contains("outside the X/Y limits")
                && msg.contains("every axis is unhomed")
                && msg.contains("home X and Y (`G28 X Y`), move the toolhead so the coil is over the bed (for example `G1 X157.5 Y127.5`), then home Z (`G28 Z`)")
                && msg.contains("xy-position")
                && !msg.contains("homing z:")
                && !msg.contains("over the bed first")),
        "{e}"
    );
    assert_eq!(m.state(), State::Ready);
    assert_eq!(m.homed(), [false; 3]);
    m.home(&[Axis::X, Axis::Y]).unwrap();
    // `home z` alone at the corner: a refusal, nothing moves or changes.
    let s0 = sim.motor_steps();
    let e = m.home(&[Axis::Z]).unwrap_err();
    assert!(matches!(&e, MachineError::Refused(s) if text(s)), "{e}");
    assert_eq!(m.homed(), [true, true, false]);
    assert_eq!(s0, sim.motor_steps());
    // A move puts the coil over the bed; then `home z` homes.
    m.move_to([Some(157.5), Some(127.5), None], 3000.0).unwrap();
    m.wait_idle().unwrap();
    m.home(&[Axis::Z]).unwrap();
    let err = m.position().toolhead[2].unwrap() - height(&sim);
    assert!(err.abs() < HOME_TOL, "{err}");
    drop(m);
    sim.stop();
}

/// An open calibration session with nothing moving is idle: the idle
/// timeout closes it as any release does (decision 6 of the daemon
/// calibration design; user decision 2026-12-16), Z unhomed.
#[test]
fn the_idle_timeout_closes_a_calibration_session() {
    let mut cfg = uncalibrated("idle-timeout");
    cfg.machine.idle_timeout = Some(Duration::from_secs(30));
    let (m, sim) = bring_up(&cfg, &opts(12.0));
    m.home(&[Axis::X, Axis::Y]).unwrap();
    m.eddy_probe_calibrate_start().unwrap();
    paper(&m, &sim);
    let open = |m: &Machine| m.eddy_probe_session().and_then(|i| i.session).is_some();
    assert!(open(&m));
    m.clock().sleep(Duration::from_secs(29));
    assert!(open(&m), "still within the timeout");
    assert_eq!(m.state(), State::Ready);
    m.clock().sleep(Duration::from_secs(2));
    assert!(!open(&m), "closed by the idle release");
    assert_eq!(m.state(), State::Configured);
    assert_eq!(m.homed(), [false; 3]);
    assert!(m.eddy_probe_calibrate_accept().is_err());
    m.shutdown().unwrap();
    drop(m);
    sim.stop();
}
