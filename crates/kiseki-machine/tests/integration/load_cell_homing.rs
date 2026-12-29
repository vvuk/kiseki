// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Z homing and probing through the SV06 ACE's load cell on the simulator
//! (`configs/sim/sovol-sv06-ace-load-cell.kdl`), in virtual time, against
//! the simulator's true contact (the nozzle's gap above the simulated bed):
//! the fitted contact is the reference, not the trigger point; `direction
//! "either"` with either sign of the cell; a probed point is the bed there.
//! Every failure ends without a height: a cell that failed to configure,
//! a failed tare, no trigger within the travel, a refused fit, a reading
//! fault and the force limit.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common::*;
use kiseki_config::{Axis, PrinterConfig};
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::*;
use kiseki_proto::{EndpointId, LoadCellConfigEp, LoadCellError};
use kiseki_sim::{RequestFate, SimLoadCellFault, SimLoadCellSpec};

/// The contact the fit must find, mm of gap: a microstep of Z (1/800 mm)
/// and the fit's placement between samples (2 mm/s at 80 SPS is 25 µm a
/// sample).
const CONTACT_TOL: f64 = 0.005;

/// The error allowed on a calibrated sample delay, s: a tenth of a
/// conversion period, 2.5 µm of Z at 2 mm/s.
const DELAY_TOL: f64 = 0.00125;

/// Z homing's move to its `xy-position` at the kinematics' 300 mm/s (the
/// default is the X/Y homing speed): the timing these scenarios were
/// recorded with. The sample phase at the contact depends on it.
const XY_FAST: &str = "axis \"z\" { homing { xy-speed 300; } }";

/// The two boards these scenarios were recorded with, without the Linux
/// host's bed sensor: another device shifts the sample phase, which some of
/// them depend on (K-1331; as for [`XY_FAST`]).
fn boards_only(mut cfg: PrinterConfig) -> PrinterConfig {
    assert_eq!(cfg.devices.pop().unwrap().name, "host");
    let n = cfg.devices.len();
    cfg.accelerometers.retain(|a| a.device < n);
    cfg.spi_buses.retain(|b| b.device < n);
    kiseki_machine::sim::with_model_calibration(cfg)
}

/// The load-cell SV06 ACE with `extra` nodes merged over it.
fn lc_with(test: &str, extra: &str) -> PrinterConfig {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("lc-{test}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("printer.kdl");
    std::fs::write(
        &f,
        format!("format-version 1\ninclude \"sovol-sv06-ace-load-cell.kdl\"\n{extra}\n"),
    )
    .unwrap();
    let mut o = opts();
    o.include_dirs.push(root().join("configs/sim"));
    boards_only(PrinterConfig::load(&f, &o).unwrap())
}

fn sv06_lc() -> PrinterConfig {
    boards_only(
        PrinterConfig::load(
            root().join("configs/sim/sovol-sv06-ace-load-cell.kdl"),
            &opts(),
        )
        .unwrap(),
    )
}

fn so(spec: SimLoadCellSpec) -> SimOptions {
    SimOptions {
        load_cell_spec: Some(spec),
        ..sim_opts([60.0, 80.0, 6.0])
    }
}

/// Home X and Y, then Z (the result of Z's homing).
fn home(m: &Machine) -> Result<Vec<HomingReport>, MachineError> {
    m.home(&[Axis::X, Axis::Y]).unwrap();
    m.home(&[Axis::Z])
}

/// The true gap with the nozzle at Z `z` over the homing point.
fn gap_at_z(m: &Machine, sim: &SimPrinter, z: f64) -> f64 {
    m.move_to([Some(110.0), Some(110.0), Some(z)], 5.0).unwrap();
    sim.bed_gap().unwrap()
}

fn homes_at_the_true_contact(spec: SimLoadCellSpec) {
    let cfg = sv06_lc();
    let (m, sim) = bring_up(&cfg, &so(spec));
    let r = home(&m).unwrap();
    let z = &r[0];
    for n in &z.notes {
        println!("{n}");
    }
    assert_eq!(z.approaches.len(), 2, "two approaches: {z:?}");
    assert!(
        z.notes
            .iter()
            .all(|n| n.contains("past the fitted contact"))
    );
    // Z ends at the homing position (0) plus the 2 mm retract.
    let p = m.position().toolhead[2].unwrap();
    assert!((p - 2.0).abs() < 1e-3, "Z {p}");
    // Z 0 is the true contact: the gap there is 0.
    let g = gap_at_z(&m, &sim, 0.0);
    assert!(g.abs() <= CONTACT_TOL, "gap at Z0: {g}");
    // The device fired past the contact (the threshold's compression and
    // the samples), and the cell was pressed less than the limit allows.
    let cell = sim.load_cells()[0].clone();
    let pen = cell.lock().unwrap().max_penetration;
    assert!(pen > 0.05 && pen < 0.4, "deepest press {pen} mm");
    drop(m);
    sim.stop();
}

#[test]
fn z_homes_at_the_fitted_contact() {
    homes_at_the_true_contact(SimLoadCellSpec::default());
}

#[test]
fn either_direction_homes_with_a_negative_cell() {
    homes_at_the_true_contact(SimLoadCellSpec {
        sign: -1.0,
        ..Default::default()
    });
}

/// Each homing touches one point of the disc of `random-distance`, with both
/// approaches, and another the next time. Z 0 and the mesh's zero are there,
/// on a sloping bed.
#[test]
fn each_homing_touches_another_point_and_the_mesh_is_zero_there() {
    let cfg = lc_with(
        "random",
        "axis \"z\" { homing { random-distance 5; } }\nbed-mesh {\n min 100 100\n max 120 120\n count 2 2\n max-range 1\n}\n",
    );
    let so = SimOptions {
        // Steep: another point 1 mm away is 0.02 mm higher or lower.
        bed_tilt: [-0.04 * 110.0, 0.02, 0.02],
        ..so(SimLoadCellSpec::default())
    };
    let (sim, links) = SimPrinter::spawn(&cfg, &so).unwrap();
    let mo = MachineOptions {
        tap_seed: Some(7),
        ..Default::default()
    };
    let m = Machine::start(cfg, links, mo).unwrap();
    m.enable().unwrap();
    let mut seen: Vec<[f64; 3]> = Vec::new();
    for _ in 0..2 {
        let r = home(&m).unwrap();
        assert_eq!(r[0].approaches.len(), 2);
        // The second approach found the bed where the first did.
        let shift = r[0].approaches[1].shift;
        assert!(shift.abs() <= 2.0 * CONTACT_TOL, "shift {shift}");
        let at = sim.toolhead();
        let far = (at[0] - 110.0).hypot(at[1] - 110.0);
        assert!(far < 5.01, "{at:?}");
        assert!(
            seen.iter()
                .all(|s| (at[0] - s[0]).hypot(at[1] - s[1]) > 0.1),
            "{at:?} {seen:?}"
        );
        seen.push(at);
        let note = r[0].notes.last().unwrap();
        let (x, y) = note
            .strip_prefix("Z homed at X")
            .and_then(|n| n.split_once(" Y"))
            .unwrap();
        let (x, y): (f64, f64) = (x.parse().unwrap(), y.parse().unwrap());
        assert!((x - at[0]).hypot(y - at[1]) < 0.02, "{note} {at:?}");
        let mesh = m.bed_mesh_calibrate(&mut |_| {}).unwrap();
        let off = (mesh.reference.0 - at[0]).hypot(mesh.reference.1 - at[1]);
        assert!(off < 0.02, "{:?} {at:?}", mesh.reference);
        m.move_to([Some(at[0]), Some(at[1]), Some(0.0)], 5.0)
            .unwrap();
        let g = sim.bed_gap().unwrap();
        assert!(g.abs() <= 2.0 * CONTACT_TOL, "gap at Z0: {g}");
    }
    drop(m);
    sim.stop();
}

#[test]
fn a_probed_point_is_the_bed_there() {
    let cfg = sv06_lc();
    let so = SimOptions {
        // The bed 0.3 mm higher toward +X over the 200 mm between the
        // z-tilt points.
        bed_tilt: [0.0, 0.0015, 0.0],
        ..so(SimLoadCellSpec::default())
    };
    let (m, sim) = bring_up(&cfg, &so);
    home(&m).unwrap();
    for x in [30.0, 190.0] {
        let p = m.probe_point(x, 110.0).unwrap();
        assert_eq!(p.kind, ProbeKind::LoadCell);
        println!("X{x}: {p:?}");
        m.move_to([Some(x), Some(110.0), Some(p.z)], 5.0).unwrap();
        let g = sim.bed_gap().unwrap();
        assert!(g.abs() <= CONTACT_TOL, "X{x}: probed {} gap {g}", p.z);
        m.move_to([None, None, Some(5.0)], 5.0).unwrap();
        // The nozzle touches the bed under itself: the same point.
        let q = m.probe(&ProbeRequest::default()).unwrap();
        assert!((q.probe.0 - x).abs() < 0.02 && (q.probe.1 - 110.0).abs() < 0.02);
        assert!(
            (q.z - p.z).abs() <= 2.0 * CONTACT_TOL,
            "X{x}: {} {}",
            q.z,
            p.z
        );
        let l = m.status().last_probe.unwrap();
        assert_eq!((l.kind, l.z), (ProbeKind::LoadCell, q.z));
    }
    drop(m);
    sim.stop();
}

#[test]
fn z_tilt_runs_through_the_load_cell() {
    let cfg = sv06_lc();
    let so = SimOptions {
        bed_tilt: [0.0, 0.002, 0.0],
        ..so(SimLoadCellSpec::default())
    };
    let (m, sim) = bring_up(&cfg, &so);
    home(&m).unwrap();
    let r = m.z_tilt_adjust(&mut |e| println!("{e:?}")).unwrap();
    println!("{r:?}");
    let t = cfg.z_tilt.clone().unwrap();
    m.home(&[Axis::Z]).unwrap();
    // The gantry follows the bed: the gap at Z0 is 0 at both ends.
    for x in [10.0, 210.0] {
        m.move_to([Some(x), Some(110.0), Some(0.0)], 50.0).unwrap();
        let g = sim.bed_gap().unwrap();
        assert!(g.abs() <= t.tolerance + CONTACT_TOL, "X{x}: gap {g}");
        m.move_to([None, None, Some(5.0)], 5.0).unwrap();
    }
    drop(m);
    sim.stop();
}

/// Homing must fail with Z not homed and the nozzle above the bed, or
/// pressed by at most `max_press` mm.
fn refuses(spec: SimLoadCellSpec, fault: SimLoadCellFault, max_press: f64) -> MachineError {
    let cfg = sv06_lc();
    let (m, sim) = bring_up(&cfg, &so(spec));
    m.home(&[Axis::X, Axis::Y]).unwrap();
    sim.load_cells()[0].lock().unwrap().fault = fault;
    let e = m.home(&[Axis::Z]).unwrap_err();
    println!("{e}");
    assert!(m.position().toolhead[2].is_none() || !m.homed()[2]);
    let pen = sim.load_cells()[0].lock().unwrap().max_penetration;
    assert!(pen <= max_press, "pressed {pen} mm");
    drop(m);
    sim.stop();
    e
}

#[test]
fn a_missing_chip_fails_the_tare_before_anything_moves() {
    // The nozzle went to the `xy-position` first: a homing error, not a
    // refusal; Z did not move toward the bed.
    let e = refuses(SimLoadCellSpec::default(), SimLoadCellFault::Missing, 0.0);
    let s = e.to_string();
    assert!(matches!(e, MachineError::Homing { .. }), "{e:?}");
    assert!(s.contains("tare: a failed reading"), "{s}");
}

#[test]
fn a_noisy_cell_fails_the_tare() {
    let e = refuses(
        SimLoadCellSpec {
            noise: 3000.0,
            ..Default::default()
        },
        SimLoadCellFault::None,
        0.0,
    );
    assert!(e.to_string().contains("tare-spread"), "{e}");
}

#[test]
fn a_frozen_reading_is_refused_at_the_arm() {
    // Equal readings pass the tare's spread; the device's stuck detection
    // leaves no good filtered value, so the arm is refused and nothing
    // moves toward the bed.
    let e = refuses(SimLoadCellSpec::default(), SimLoadCellFault::Stuck, 0.0);
    assert!(matches!(e, MachineError::Homing { .. }), "{e:?}");
    assert!(e.to_string().contains("trigger was refused"), "{e}");
}

#[test]
fn a_wrong_direction_stops_at_the_force_limit() {
    let cfg = lc_with(
        "lc-positive",
        "load-cell \"nozzle\" { direction \"positive\"; }",
    );
    let (m, sim) = bring_up(
        &cfg,
        &so(SimLoadCellSpec {
            sign: -1.0,
            ..Default::default()
        }),
    );
    m.home(&[Axis::X, Axis::Y]).unwrap();
    let e = m.home(&[Axis::Z]).unwrap_err();
    println!("{e}");
    assert!(matches!(e, MachineError::Faulted(_)), "{e:?}");
    assert!(e.to_string().contains("LoadCellForceLimit"), "{e}");
    // Stopped near the limit (150 000 counts at 340 000 counts/mm: 0.44
    // mm) plus the relayed stop's travel, not driven on.
    let pen = sim.load_cells()[0].lock().unwrap().max_penetration;
    assert!(pen < 0.44 + 0.3, "pressed {pen} mm");
    drop(m);
    sim.stop();
}

#[test]
fn no_trigger_within_the_probe_depth_is_an_error() {
    // A cell too soft to reach the threshold within a probe descent
    // (6.5 mm from the lift: 34 000 counts would need 7 mm at 5 000
    // counts/mm). Homed with the default cell, then softened.
    let cfg = sv06_lc();
    let (m, sim) = bring_up(&cfg, &so(SimLoadCellSpec::default()));
    home(&m).unwrap();
    sim.load_cells()[0].lock().unwrap().spec.stiffness_per_mm = 4_000.0;
    let e = m.probe_point(110.0, 110.0).unwrap_err();
    println!("{e}");
    assert!(matches!(e, MachineError::Probe(_)), "{e:?}");
    assert!(e.to_string().contains("did not trigger"), "{e}");
    assert_eq!(m.state(), State::Ready);
    drop(m);
    sim.stop();
}

#[test]
fn a_scattered_press_is_refused_by_the_fit() {
    // Noise that the (widened) tare spread lets through but that
    // scatters the press about the hinge by more than 10 % of the rise:
    // the fit refuses, homing ends without a reference.
    let cfg = lc_with(
        "lc-noisy-fit",
        "load-cell \"nozzle\" { tare-spread 30000; }",
    );
    let (m, sim) = bring_up(
        &cfg,
        &so(SimLoadCellSpec {
            noise: 12_000.0,
            ..Default::default()
        }),
    );
    m.home(&[Axis::X, Axis::Y]).unwrap();
    let e = m.home(&[Axis::Z]).unwrap_err();
    println!("{e}");
    assert!(matches!(e, MachineError::Homing { .. }), "{e:?}");
    assert!(e.to_string().contains("contact fit was refused"), "{e}");
    assert!(!m.homed()[2]);
    assert_eq!(m.state(), State::Ready);
    drop(m);
    sim.stop();
}

#[test]
fn a_cell_that_failed_to_configure_cannot_home() {
    let cfg = sv06_lc();
    let tool = cfg.load_cells[0].device;
    let (sim, links) = SimPrinter::spawn(&cfg, &so(SimLoadCellSpec::default())).unwrap();
    sim.device(tool).hook_requests(Some(Box::new(move |key, _| {
        if key == LoadCellConfigEp::REQ_ID {
            RequestFate::answer(&Err::<(), _>(LoadCellError::BadParameter))
        } else {
            RequestFate::Pass
        }
    })));
    let m = Machine::start(cfg, links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    m.home(&[Axis::X, Axis::Y]).unwrap();
    let before = sim.toolhead();
    let e = m.home(&[Axis::Z]).unwrap_err();
    println!("{e}");
    assert!(matches!(e, MachineError::Refused(_)), "{e:?}");
    assert!(e.to_string().contains("not configured"), "{e}");
    assert_eq!(sim.toolhead(), before, "nothing moved");
    drop(m);
    sim.stop();
}

#[test]
fn the_delay_calibration_measures_saves_and_applies_the_delay() {
    // The simulated chip averages over four conversions: its readings
    // stand for the force two periods (25 ms at 80 SPS) before their read,
    // not the configured half period (6.25 ms). At 2 mm/s that puts the
    // fitted contact 37.5 µm too deep.
    let cfg = lc_with("lc-delay", XY_FAST);
    let spec = SimLoadCellSpec {
        filter_periods: 4,
        ..Default::default()
    };
    let (m, sim) = bring_up(&cfg, &so(spec));
    home(&m).unwrap();
    let before = gap_at_z(&m, &sim, 0.0);
    println!("gap at Z0 before: {before}");
    // Z 0 set at the too-deep contact: the nozzle presses into the bed
    // there.
    assert!(before < -0.02, "the wrong delay homes too deep: {before}");
    let r = m.load_cell_calibrate_delay(3).unwrap();
    println!("{r:?}");
    assert_eq!(r.speeds, (1.0, 2.0));
    assert!((r.old_delay_s - 0.00625).abs() < 1e-12);
    assert!(
        (r.new_delay_s - 0.025).abs() < DELAY_TOL,
        "measured {} s",
        r.new_delay_s
    );
    // The touches repeat: the result's standard error is within the
    // saving bound.
    assert!(r.error_sd_s <= CALIBRATE_DELAY_MAX_ERROR_PERIODS * r.period_s);
    let saved = std::fs::read_to_string(&r.saved).unwrap();
    assert!(saved.contains("load-cell \"nozzle\""), "{saved}");
    assert!(saved.contains("depends-on load-cell \"nozzle\""), "{saved}");
    assert!(saved.contains("sample-delay 0.02"), "{saved}");
    // Z's reference was set with the old delay: no longer homed.
    assert_eq!(m.homed(), [true, true, false]);
    // In force at once: homing now finds the true contact.
    m.home(&[Axis::Z]).unwrap();
    let after = gap_at_z(&m, &sim, 0.0);
    assert!(after.abs() <= CONTACT_TOL, "gap at Z0 after: {after}");
    // And the next start loads it (the saved data is the last layer).
    let again = PrinterConfig::load(&cfg.file, &{
        let mut o = opts();
        o.include_dirs.push(root().join("configs/sim"));
        o
    })
    .unwrap();
    assert!((again.load_cells[0].sample_delay_s - r.new_delay_s).abs() < 1e-6);
    drop(m);
    sim.stop();
}

#[test]
fn the_delay_calibration_holds_at_other_sample_phases() {
    // As above, with the readings falling elsewhere on the knee, which the
    // four-conversion average rounds over 50 ms: a fit that takes it for
    // sharp measures 20 to 22 ms at these.
    for start_ms in [3, 23] {
        let cfg = lc_with(&format!("lc-delay-{start_ms}"), XY_FAST);
        let spec = SimLoadCellSpec {
            filter_periods: 4,
            ..Default::default()
        };
        let (m, sim) = bring_up(&cfg, &so(spec));
        m.home(&[Axis::X, Axis::Y]).unwrap();
        sim.clock()
            .sleep(std::time::Duration::from_millis(start_ms));
        m.home(&[Axis::Z]).unwrap();
        let r = m.load_cell_calibrate_delay(5).unwrap();
        println!("{start_ms} ms: {r:?}");
        assert!(
            (r.new_delay_s - 0.025).abs() < DELAY_TOL,
            "start {start_ms} ms: measured {} s",
            r.new_delay_s
        );
        drop(m);
        sim.stop();
    }
}

#[test]
fn the_delay_calibration_needs_z_homing_through_the_load_cell() {
    let cfg = kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(root().join("configs/printers/sovol-sv06-ace.kdl"), &opts()).unwrap(),
    );
    let (m, sim) = bring_up(&cfg, &so(SimLoadCellSpec::default()));
    home(&m).unwrap();
    let e = m.load_cell_calibrate_delay(3).unwrap_err();
    assert!(matches!(e, MachineError::Refused(_)), "{e:?}");
    assert!(
        e.to_string().contains("does not home through a load cell"),
        "{e}"
    );
    drop(m);
    sim.stop();
}

/// Home Z from `z` with `extra` merged over the config; the gap at Z0, or
/// the error (Z then not homed).
fn homes_from(test: &str, extra: &str, spec: SimLoadCellSpec, z: f64) -> Result<f64, String> {
    // The approach starts from `z`.
    let cfg = no_z_hop(lc_with(test, extra));
    let (m, sim) = bring_up(
        &cfg,
        &SimOptions {
            load_cell_spec: Some(spec),
            ..sim_opts([60.0, 80.0, z])
        },
    );
    m.home(&[Axis::X, Axis::Y]).unwrap();
    let r = match m.home(&[Axis::Z]) {
        Ok(r) => {
            for n in &r[0].notes {
                println!("{test}: {n}");
            }
            Ok(gap_at_z(&m, &sim, 0.0))
        }
        Err(e) => {
            assert!(!m.homed()[2], "{test}: Z homed after {e}");
            // Every refusal stops within the trigger's press past where
            // the nozzle started (0.1 mm and the stop's travel).
            let pen = sim.load_cells()[0].lock().unwrap().max_penetration;
            assert!(pen <= (-z).max(0.0) + 0.2, "{test}: pressed {pen} mm");
            Err(e.to_string())
        }
    };
    drop(m);
    sim.stop();
    r
}

/// Home Z from `z` at probe-speed `v`, a first approach past half the
/// simulator's tick wrap (10 MHz: 429 s, half 214 s); the gap at Z0 must
/// be 0.
fn homes_over_the_tick_wrap(v: f64, z: f64) {
    let g = homes_from(
        &format!("lc-wrap-{v}-{z}"),
        &format!("load-cell \"nozzle\" {{ probe-speed {v}; }}"),
        SimLoadCellSpec::default(),
        z,
    )
    .unwrap();
    assert!(g.abs() <= CONTACT_TOL, "v{v} from Z{z}: gap at Z0 {g}");
}

#[test]
fn an_approach_longer_than_half_the_tick_wrap_homes() {
    // 241 s.
    homes_over_the_tick_wrap(1.0, 240.0);
}

#[test]
fn a_slower_approach_longer_than_half_the_tick_wrap_homes() {
    // 301 s.
    homes_over_the_tick_wrap(0.5, 150.0);
}

#[test]
fn the_delay_calibration_needs_three_touches_per_speed() {
    // Two touches give no scatter to judge the result by.
    let cfg = sv06_lc();
    let (m, sim) = bring_up(&cfg, &so(SimLoadCellSpec::default()));
    home(&m).unwrap();
    let e = m.load_cell_calibrate_delay(2).unwrap_err();
    assert!(matches!(e, MachineError::Refused(_)), "{e:?}");
    assert!(e.to_string().contains("SAMPLES must be 3 to 50"), "{e}");
    drop(m);
    sim.stop();
}

/// Single-approach homing (`second-approach #false`) at `v` mm/s and `a`
/// mm/s^2 from Z `z` with the chip filtering over `fp` periods (its delay
/// longer than the configured one); the error or the gap at Z0.
fn single_approach_from(v: f64, a: f64, fp: u32, z: f64) -> Result<f64, String> {
    homes_from(
        &format!("lc-single-{v}-{a}-{fp}-{z}"),
        &format!(
            "load-cell \"nozzle\" {{ probe-speed {v}; probe-accel {a}; }}\naxis \"z\" {{ homing {{ second-approach #false; xy-speed 300; }} }}"
        ),
        SimLoadCellSpec {
            filter_periods: fp,
            ..Default::default()
        },
        z,
    )
}

#[test]
fn a_contact_at_the_least_free_travel_is_fitted() {
    // The longest filter the fit allows for, a fast start (few readings
    // of the acceleration) and the contact 2 % past the least travel: the
    // readings on the rounding do not leave too few in free air.
    let (v, a) = (2.0, 1000.0);
    let need =
        v * v / (2.0 * a) + f64::from(kiseki_config::load_cell::READINGS_BEFORE_CONTACT) * v / 80.0;
    let g = homes_from(
        "lc-least-travel",
        &format!(
            "load-cell \"nozzle\" {{ probe-speed {v}; probe-accel {a}; sample-delay 0.025; }}\naxis \"z\" {{ max-accel {a}; homing {{ second-approach #false; xy-speed 300; }} }}"
        ),
        SimLoadCellSpec {
            filter_periods: 4,
            ..Default::default()
        },
        1.02 * need,
    )
    .unwrap();
    assert!(g.abs() <= CONTACT_TOL, "gap at Z0 {g}");
}

#[test]
fn a_start_pressed_into_the_bed_is_refused_by_the_free_travel() {
    // Started pressed, the force rises from the start; slow acceleration
    // and a lagging chip filter made the ramp's readings look like free
    // air, and a contact 32 um deep passed. The contact must lie the
    // acceleration and six readings at speed from the start.
    for (v, a, fp, z) in [(0.5, 0.5, 4, -0.03), (1.0, 1.0, 4, -0.02)] {
        let e = single_approach_from(v, a, fp, z).unwrap_err();
        println!("v{v} a{a} filter {fp} from Z{z}: {e}");
        assert!(
            e.contains("from the start of the approach") || e.contains("free air"),
            "{e}"
        );
    }
    // The same settings from above the bed home at the contact (the
    // chip's lag biases it by the delay error alone: (4/2 - 1/2) periods
    // at 0.5 mm/s and 80 SPS, 9.4 um deep).
    let g = single_approach_from(0.5, 0.5, 4, 3.0).unwrap();
    assert!((g + 0.0094).abs() <= CONTACT_TOL, "gap at Z0 {g}");
}

/// Nothing the machine says makes the clients ask for a lift
/// (`kiseki_api::NOZZLE_ON_BED`).
fn no_lift_asked(e: &MachineError) {
    assert!(!kiseki_api::nozzle_on_bed(&e.to_string()), "{e}");
}

#[test]
fn a_reading_shifted_since_the_last_homing_is_the_new_tare() {
    // A hotend heating the cell between two homings: more than the
    // threshold (34 000), either way.
    let cfg = sv06_lc();
    let (m, sim) = bring_up(&cfg, &so(SimLoadCellSpec::default()));
    home(&m).unwrap();
    let cell = sim.load_cells()[0].clone();
    for shift in [63_000.0, -63_000.0] {
        cell.lock().unwrap().heat_offset = shift;
        m.home(&[Axis::Z]).unwrap();
        let g = gap_at_z(&m, &sim, 0.0);
        assert!(g.abs() <= CONTACT_TOL, "shift {shift}: gap at Z0 {g}");
    }
    drop(m);
    sim.stop();
}

#[test]
fn a_nozzle_pressed_since_the_last_homing_is_pressed_by_the_trigger_at_most() {
    // Homed, then the nozzle lowered 0.3 mm into the bed: homing tares on
    // the press, stops at the threshold above it, and has no free air to
    // fit a contact from. Without the hop,
    // which lifts the nozzle first.
    let cfg = no_z_hop(sv06_lc());
    let (m, sim) = bring_up(&cfg, &so(SimLoadCellSpec::default()));
    home(&m).unwrap();
    m.move_to([Some(110.0), Some(110.0), Some(0.0)], 5.0)
        .unwrap();
    m.force_move([None, None, Some(-0.3)], Some(1.0)).unwrap();
    let pressed = -sim.bed_gap().unwrap();
    assert!(pressed > 0.25, "pressed {pressed}");
    let e = m.home(&[Axis::Z]).unwrap_err();
    println!("{e}");
    no_lift_asked(&e);
    assert!(!m.homed()[2]);
    let pen = sim.load_cells()[0].lock().unwrap().max_penetration;
    assert!(e.to_string().contains("to where it started"), "{e}");
    assert!(
        (pressed + 0.05..=pressed + 0.2).contains(&pen),
        "{pen} mm (was {pressed})"
    );
    // Lifted, homing finds the contact again.
    m.force_move([None, None, Some(2.0)], Some(5.0)).unwrap();
    home(&m).unwrap();
    let g = gap_at_z(&m, &sim, 0.0);
    assert!(g.abs() <= CONTACT_TOL, "gap at Z0 {g}");
    drop(m);
    sim.stop();
}

#[test]
fn a_first_approach_started_pressed_adds_at_most_the_trigger_press() {
    // Just started, the nozzle resting 0.2 mm into the bed: the tare includes the press, the device stops at the
    // threshold above it (34 000 counts at 340 000 counts/mm, 0.1 mm)
    // plus the stop's travel, and the fit refuses.
    let e = homes_from("lc-first-pressed", "", SimLoadCellSpec::default(), -0.2);
    println!("{e:?}");
    let e = e.unwrap_err();
    assert!(
        e.contains("from the start of the approach") || e.contains("contact fit was refused"),
        "{e}"
    );
}

#[test]
fn retries_on_a_nozzle_started_pressed_do_not_press_further() {
    // Unhomed with the nozzle 0.2 mm into the bed, G28 four times (a
    // START_PRINT retry): each try is refused, and moves Z back up off
    // the bed before it reports, so the next one tares where the first
    // started and presses no deeper than the first did. Without the hop,
    // which lifts the nozzle first.
    let cfg = no_z_hop(sv06_lc());
    let (m, sim) = bring_up(
        &cfg,
        &SimOptions {
            load_cell_spec: Some(SimLoadCellSpec::default()),
            ..sim_opts([60.0, 80.0, -0.2])
        },
    );
    let cell = sim.load_cells()[0].clone();
    let mut first = None;
    for k in 1..=4 {
        m.home(&[Axis::X, Axis::Y]).unwrap();
        let e = m.home(&[Axis::Z]).unwrap_err();
        let pen = cell.lock().unwrap().max_penetration;
        let gap = sim.bed_gap().unwrap();
        println!("try {k}: deepest press {pen:.3} mm, gap now {gap:.3}: {e}");
        assert!(e.to_string().contains("Z moved back up"), "{e}");
        no_lift_asked(&e);
        // Back where it started (0.2 mm in), not left at the stop.
        assert!((gap + 0.2).abs() < 0.01, "try {k}: gap {gap}");
        // Each try stops within a reading's travel (25 um at 2 mm/s) of
        // the first: the stop's timing, not a ratchet.
        let f = *first.get_or_insert(pen);
        assert!(pen <= f + 0.025, "try {k}: pressed {pen} mm, the first {f}");
        assert!(pen <= 0.2 + 0.2, "try {k}: pressed {pen} mm");
        assert_eq!(m.state(), State::Ready);
    }
    drop(m);
    sim.stop();
}

#[test]
fn an_approach_stopped_by_a_fault_does_not_refuse_the_next() {
    // The wrong `direction`: the device stops at the force limit and
    // faults, and nothing moves back. After recover the next approach
    // tares there and runs, to the limit again.
    let cfg = lc_with(
        "lc-after-fault",
        "load-cell \"nozzle\" { direction \"positive\"; }",
    );
    let (m, sim) = bring_up(
        &cfg,
        &so(SimLoadCellSpec {
            sign: -1.0,
            ..Default::default()
        }),
    );
    for k in 1..=2 {
        m.home(&[Axis::X, Axis::Y]).unwrap();
        let e = m.home(&[Axis::Z]).unwrap_err();
        assert!(e.to_string().contains("LoadCellForceLimit"), "try {k}: {e}");
        assert!(e.to_string().contains("raise it before homing"), "{e}");
        no_lift_asked(&e);
        m.recover().unwrap();
        m.enable().unwrap();
    }
    drop(m);
    sim.stop();
}

/// With the telemetry tap's sink attached, the readings of every homing
/// approach and of `LOAD_CELL_READ` reach the feed as `load_cell` records:
/// in tick order, on the snapshots' time base, with the tare and the
/// trigger of each approach, the press visible past the threshold.
#[test]
fn the_readings_of_homing_and_a_read_reach_the_feed() {
    use kiseki_machine::telemetry::{INTERVAL, Sink, Tap, TapOptions};
    use kiseki_telemetry::{LoadCellRec, Record};
    let cfg = sv06_lc();
    // Z 6 after the hop: a longer approach has more readings than are kept.
    let (m, sim) = bring_up(
        &cfg,
        &SimOptions {
            load_cell_spec: Some(SimLoadCellSpec::default()),
            ..sim_opts([60.0, 80.0, 1.0])
        },
    );
    let m = std::sync::Arc::new(m);
    let (sink, rx) = Sink::channel_with(100_000);
    let tap = Tap::start(
        &m,
        TapOptions {
            source: "test".into(),
            interval: INTERVAL,
            sink: Some(sink),
        },
    )
    .unwrap();
    m.clock().sleep(INTERVAL * 2);
    home(&m).unwrap();
    m.clock().sleep(INTERVAL * 4);
    let read_from = rx.try_iter().collect::<Vec<_>>();
    let r = m.load_cell_read(Some("nozzle"), 0.5).unwrap();
    m.clock().sleep(INTERVAL * 4);
    tap.stop();
    let after: Vec<_> = rx.try_iter().collect();
    let hello = read_from.iter().find_map(|i| match &i.record {
        Record::Hello(h) => Some(h.clone()),
        _ => None,
    });
    let lc = &hello.unwrap().load_cells;
    assert_eq!(lc.len(), 1);
    assert_eq!(
        (lc[0].name.as_str(), lc[0].rate_sps, lc[0].threshold),
        ("nozzle", 80, 34_000)
    );
    assert_eq!(lc[0].direction, "either");
    let recs = |items: &[kiseki_machine::telemetry::FeedItem]| -> Vec<LoadCellRec> {
        items
            .iter()
            .filter_map(|i| match &i.record {
                Record::LoadCell(r) => Some(r.clone()),
                _ => None,
            })
            .collect()
    };
    let snap_t: Vec<f64> = read_from
        .iter()
        .filter_map(|i| match &i.record {
            Record::Snap(s) => Some(s.t_s),
            _ => None,
        })
        .collect();
    let homing = recs(&read_from);
    assert!(!homing.is_empty(), "no load-cell records while homing");
    let ticks: Vec<u64> = homing.iter().flat_map(|r| r.ticks.clone()).collect();
    let times: Vec<f64> = homing.iter().flat_map(|r| r.sample_t_s.clone()).collect();
    assert!(ticks.windows(2).all(|w| w[1] > w[0]), "ticks in order");
    assert!(times.windows(2).all(|w| w[1] >= w[0]), "times in order");
    // Two approaches of at least the tare and the press, at 80 a second.
    assert!(ticks.len() > 40, "{} readings", ticks.len());
    assert!(homing.iter().all(|r| r.dropped == 0));
    // Each reading on the snapshots' time base, written after it was
    // read (homing holds the machine, so its readings come with the first
    // snapshot after each approach), and after the tap started.
    let last_snap = snap_t.last().copied().unwrap();
    for r in &homing {
        assert!(r.t_s <= last_snap + INTERVAL.as_secs_f64());
        for t in &r.sample_t_s {
            assert!(*t <= r.t_s && *t > 0.0, "{t} in record {}", r.t_s);
        }
    }
    assert!(homing.windows(2).all(|w| w[1].t_s >= w[0].t_s));
    let marks: Vec<_> = homing.iter().flat_map(|r| r.marks.clone()).collect();
    let kinds: Vec<&str> = marks.iter().map(|k| k.kind.as_str()).collect();
    assert_eq!(kinds, ["tare", "trigger", "end", "tare", "trigger", "end"]);
    assert!(homing.iter().all(|r| r.marks_dropped == 0));
    // Past each trigger the force from its tare passes the threshold.
    for pair in marks.chunks(3) {
        let (tare, trig) = (pair[0].counts.unwrap(), pair[1].t_s);
        assert!(pair[0].t_s < trig && trig < pair[2].t_s);
        let peak = homing
            .iter()
            .flat_map(|r| r.sample_t_s.iter().zip(&r.counts))
            .filter(|(t, _)| **t >= trig && **t < trig + 0.2)
            .filter_map(|(_, c)| *c)
            .map(|c| (i64::from(c) - i64::from(tare)).abs())
            .max()
            .unwrap();
        assert!(peak >= 34_000, "peak {peak} after the trigger at {trig}");
    }
    // LOAD_CELL_READ: its readings, no marks.
    let read = recs(&after);
    let n: usize = read.iter().map(|r| r.ticks.len()).sum();
    assert!(
        n >= r.summary.count,
        "{n} on the feed, {} read",
        r.summary.count
    );
    assert!(read.iter().all(|r| r.marks.is_empty()));
    // The last approach ended: no tare applies to the read's readings.
    for t in read.iter().flat_map(|r| r.sample_t_s.iter()) {
        assert_eq!(tare_in_force(&marks, *t), None, "reading at {t}");
    }
    drop(m);
    sim.stop();
}

/// The tare a viewer applies to a reading at `t`: that of the newest
/// `tare` or `end` mark at or before it, if it is a tare.
fn tare_in_force(marks: &[kiseki_telemetry::LoadCellMark], t: f64) -> Option<i32> {
    marks
        .iter()
        .rfind(|k| (k.kind == "tare" || k.kind == "end") && k.t_s <= t)
        .and_then(|k| if k.kind == "tare" { k.counts } else { None })
}

/// A bed mesh holds the machine for every point, so the tap's buffer
/// overflows: the readings kept are the last ones, and the marks with
/// them. Each reading kept is shown against its own approach's tare (or
/// none, at rest before it), the marks dropped are counted, and each
/// approach kept has a press past the threshold from its tare.
#[test]
fn a_mesh_keeps_each_reading_with_its_approach_s_tare() {
    use kiseki_machine::telemetry::{INTERVAL, Sink, Tap, TapOptions};
    use kiseki_telemetry::Record;
    let cfg = lc_with(
        "lcmesh",
        "bed-mesh {\n min 20 20\n max 200 200\n count 5 5\n max-range 1\n tolerance 0.005\n}\n",
    );
    let (m, sim) = bring_up(&cfg, &so(SimLoadCellSpec::default()));
    let m = std::sync::Arc::new(m);
    let (sink, rx) = Sink::channel_with(1_000_000);
    let tap = Tap::start(
        &m,
        TapOptions {
            source: "test".into(),
            interval: INTERVAL,
            sink: Some(sink),
        },
    )
    .unwrap();
    m.clock().sleep(INTERVAL * 2);
    home(&m).unwrap();
    m.clock().sleep(INTERVAL * 4);
    let _ = rx.try_iter().count();
    m.bed_mesh_calibrate(&mut |_| {}).unwrap();
    m.clock().sleep(INTERVAL * 4);
    tap.stop();
    let recs: Vec<_> = rx
        .try_iter()
        .filter_map(|i| match i.record {
            Record::LoadCell(r) => Some(r),
            _ => None,
        })
        .collect();
    let dropped: u64 = recs.iter().map(|r| r.dropped).sum();
    let marks_dropped: u64 = recs.iter().map(|r| r.marks_dropped).sum();
    let marks: Vec<_> = recs.iter().flat_map(|r| r.marks.clone()).collect();
    let readings: Vec<(f64, Option<i32>)> = recs
        .iter()
        .flat_map(|r| r.sample_t_s.iter().copied().zip(r.counts.iter().copied()))
        .collect();
    // The buffer overflowed, and the marks went with the readings.
    assert!(
        dropped > 0 && marks_dropped > 0,
        "{dropped} {marks_dropped}"
    );
    assert!(readings.len() > 1000, "{} readings", readings.len());
    // The marks kept: whole approaches (tare, trigger, end), the first
    // perhaps the tare in force at the oldest reading.
    let kinds: Vec<&str> = marks.iter().map(|k| k.kind.as_str()).collect();
    assert!(kinds.len() >= 6, "{kinds:?}");
    assert!(
        kinds.chunks(3).all(|c| c[0] == "tare"
            && c.get(1).is_none_or(|k| *k == "trigger")
            && c.get(2).is_none_or(|k| *k == "end")),
        "{kinds:?}"
    );
    assert!(marks.windows(2).all(|w| w[1].t_s >= w[0].t_s));
    // Each reading inside an approach (between its tare and its end), or
    // at rest before the next approach's tare: none after the last end,
    // none between an end and the next tare.
    for (t, _) in &readings {
        let next = marks.iter().find(|k| k.t_s > *t);
        match tare_in_force(&marks, *t) {
            Some(_) => assert!(next.is_some_and(|k| k.kind != "tare"), "reading at {t}"),
            None => assert!(next.is_some_and(|k| k.kind == "tare"), "reading at {t}"),
        }
    }
    // Past each trigger kept the force from its approach's tare passes
    // the threshold.
    for c in marks.chunks(3).filter(|c| c.len() == 3) {
        let (tare, trig, end) = (c[0].counts.unwrap(), c[1].t_s, c[2].t_s);
        let peak = readings
            .iter()
            .filter(|(t, _)| *t >= trig && *t <= end)
            .filter_map(|(_, v)| *v)
            .map(|v| (i64::from(v) - i64::from(tare)).abs())
            .max();
        if let Some(peak) = peak {
            assert!(peak >= 34_000, "peak {peak} after the trigger at {trig}");
        }
    }
    drop(m);
    sim.stop();
}
