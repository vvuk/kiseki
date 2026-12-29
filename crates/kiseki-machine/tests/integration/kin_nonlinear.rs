// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The kinematics seam's failure paths end to end on the simulator, with
//! the test-only kinematics (`kiseki_config::kinematics::testing`,
//! Lific K-593): each test
//! switches on one behaviour (an unreachable region, no position, missing
//! or wider shares, motor-space homing, no exact map) and checks the end
//! state, not only the error: homed axes, machine state, motors at rest,
//! nothing sent, drivers restored.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common::*;
use kiseki_config::kinematics::testing::{Region, Switch, TestOptions, install};
use kiseki_config::{Axis, PrinterConfig};
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::*;
use std::time::Duration;

/// `cfg` with the test kinematics `opts` installed (past validation).
fn nl(mut cfg: PrinterConfig, opts: TestOptions) -> PrinterConfig {
    install(&mut cfg, opts);
    cfg
}

fn ender(opts: TestOptions) -> PrinterConfig {
    nl(config("ender3-skr-mini-test-fixture.kdl"), opts)
}

/// A disc of radius `r` around the bed centre the kinematics reaches.
fn disc(r: f64) -> Option<Region> {
    Some(Region {
        centre: [117.5, 117.5],
        radius: r,
        keep_out: false,
    })
}

/// A disc it does not reach.
fn hole(x: f64, y: f64, r: f64) -> Option<Region> {
    Some(Region {
        centre: [x, y],
        radius: r,
        keep_out: true,
    })
}

/// Motors still: no step for a second of virtual time.
fn at_rest(m: &Machine, sim: &SimPrinter) -> Vec<i64> {
    let s = sim.motor_steps();
    m.clock().sleep(Duration::from_secs(1));
    assert_eq!(sim.motor_steps(), s, "motors moved");
    s
}

fn stop(m: Machine, sim: SimPrinter) {
    drop(m);
    sim.stop();
}

fn refused(e: &MachineError, has: &str) {
    match e {
        MachineError::Refused(t) => assert!(t.contains(has), "{t}"),
        e => panic!("not a refusal: {e:?}"),
    }
}

// ------------------------------------------------------------ bring-up

/// A kinematics without an exact map started past validation (the
/// config built in the test): bring-up's backstop refuses it before any
/// device is configured or energised (no driver register written).
#[test]
fn bring_up_refuses_a_kinematics_without_an_exact_map() {
    let cfg = ender(kiseki_config::kinematics::testing::TestPreset::Warp.options());
    let (sim, links) = SimPrinter::spawn(&cfg, &sim_opts([100.0, 100.0, 30.0])).unwrap();
    let tmc = |sim: &SimPrinter| {
        let t = sim.device(0).tmc();
        let t = t.lock().unwrap();
        t.chips
            .iter()
            .map(|c| (c.raw(0x00), c.raw(0x10), c.raw(0x6C)))
            .collect::<Vec<_>>()
    };
    let before = tmc(&sim);
    let Err(e) = Machine::start(cfg, links, MachineOptions::default()) else {
        panic!("bring-up refuses")
    };
    assert!(
        e.to_string()
            .contains(kiseki_config::kinematics::NEEDS_FITTED_SEGMENTS),
        "{e}"
    );
    assert_eq!(tmc(&sim), before, "a driver was configured");
    assert!(sim.motor_steps().iter().all(|&s| s == 0));
    sim.stop();
}

/// A worst share the step rates cannot carry is refused at bring-up
/// (`check_step_rates` reads `worst_axis_share`).
#[test]
fn bring_up_checks_step_rates_on_the_worst_share() {
    let cfg = ender(TestOptions {
        worst_extra: 100.0,
        ..Default::default()
    });
    let (sim, links) = SimPrinter::spawn(&cfg, &sim_opts([100.0, 100.0, 30.0])).unwrap();
    let Err(e) = Machine::start(cfg, links, MachineOptions::default()) else {
        panic!("bring-up refuses")
    };
    assert!(matches!(e, MachineError::StepRate { .. }), "{e:?}");
    sim.stop();
}

/// With every behaviour off the test kinematics runs a printer exactly as
/// the linear one: the same steps after homing and a move.
#[test]
fn plain_test_kinematics_moves_as_the_linear_one() {
    let run = |cfg: &PrinterConfig| {
        let (m, sim) = bring_up(cfg, &sim_opts([100.0, 100.0, 30.0]));
        m.home(&[]).unwrap();
        m.move_to([Some(50.0), Some(60.0), Some(10.0)], 100.0)
            .unwrap();
        let s = at_rest(&m, &sim);
        let p = m.position().toolhead;
        stop(m, sim);
        (s, p)
    };
    let lin = config("ender3-skr-mini-test-fixture.kdl");
    assert_eq!(run(&lin), run(&ender(TestOptions::default())));
}

/// The simulator's start must be reachable: `spawn` refuses one outside
/// the reach disc.
#[test]
fn sim_refuses_an_unreachable_start() {
    let cfg = ender(TestOptions {
        reach: disc(50.0),
        ..Default::default()
    });
    let Err(e) = SimPrinter::spawn(&cfg, &sim_opts([10.0, 10.0, 30.0])) else {
        panic!("spawn refuses")
    };
    assert!(
        e.contains("simulated start position") && e.contains("reach disc"),
        "{e}"
    );
}

// ------------------------------------------------------ unreachable moves

/// `move_to` (the single-move path through `move_toolhead`) to a point in
/// the box outside the reach disc, and along a line that crosses the
/// keep-out disc: refused, nothing sent, homed and Ready.
#[test]
fn unreachable_single_moves_are_refused_with_nothing_sent() {
    // The hole is off the homing paths (to X/Y 0, then to the Z
    // `xy-position` 117.5, 117.5).
    // `check_move` comes first, so a target inside the hole is refused as
    // a line that crosses it; the forward map's own refusal is what
    // `motor_targets` (no line) gives.
    for (to, has) in [
        ([60.0, 155.0], "crosses the test kinematics' reach disc"),
        ([80.0, 150.0], "crosses the test kinematics' reach disc"),
    ] {
        let cfg = ender(TestOptions {
            reach: hole(60.0, 150.0, 10.0),
            ..Default::default()
        });
        let (m, sim) = bring_up(&cfg, &sim_opts([117.5, 117.5, 30.0]));
        m.home(&[]).unwrap();
        m.move_to([Some(40.0), Some(117.5), Some(10.0)], 100.0)
            .unwrap();
        m.move_to([None, Some(150.0), None], 100.0).unwrap();
        let before = at_rest(&m, &sim);
        let pos = m.position();
        let e = m
            .move_to([Some(to[0]), Some(to[1]), None], 100.0)
            .unwrap_err();
        refused(&e, has);
        assert_eq!(at_rest(&m, &sim), before);
        assert_eq!(m.position(), pos);
        assert_eq!(m.state(), State::Ready);
        assert_eq!(m.homed(), [true; 3]);
        let e = m.motor_targets([60.0, 155.0, 5.0]).unwrap_err();
        refused(&e, "is inside the test kinematics' reach disc");
        assert!(m.motor_targets([60.0, 135.0, 5.0]).is_ok());
        // The machine still moves where it can reach.
        m.move_to([Some(40.0), Some(110.0), None], 100.0).unwrap();
        stop(m, sim);
    }
}

/// Queued moves (`queue_move`: `move_spec`'s `check_move` and forward
/// map): an unreachable one is refused with nothing queued; the queue
/// then runs exactly as if it had never been offered (same steps, same
/// final position).
#[test]
fn unreachable_queued_move_is_refused_with_nothing_queued() {
    let cfg = ender(TestOptions {
        reach: hole(60.0, 150.0, 10.0),
        ..Default::default()
    });
    let run = |offer: bool| {
        let (m, sim) = bring_up(&cfg, &sim_opts([117.5, 117.5, 30.0]));
        m.home(&[]).unwrap();
        m.move_to([Some(30.0), Some(117.5), Some(10.0)], 100.0)
            .unwrap();
        m.move_to([None, Some(150.0), None], 100.0).unwrap();
        m.queue_move([Some(40.0), Some(150.0), None], None, 100.0)
            .unwrap();
        if offer {
            let pose = m.queued_pose().unwrap();
            let e = m
                .queue_move([Some(80.0), Some(150.0), None], None, 100.0)
                .unwrap_err();
            refused(&e, "crosses the test kinematics' reach disc");
            assert_eq!(m.queued_pose().unwrap(), pose);
            assert_eq!(m.state(), State::Ready);
        }
        m.queue_move([Some(40.0), Some(120.0), None], None, 100.0)
            .unwrap();
        m.wait_idle().unwrap();
        let s = at_rest(&m, &sim);
        let p = m.position();
        stop(m, sim);
        (s, p)
    };
    assert_eq!(run(true), run(false));
}

/// The guarded probing travel (`plan_guarded`): a probe point whose
/// travel crosses the keep-out disc is refused before anything is sent.
#[test]
fn unreachable_guarded_travel_is_refused_with_nothing_sent() {
    let cfg = nl(
        config("ender3-skr-mini-eddy.kdl"),
        TestOptions {
            reach: hole(100.0, 60.0, 10.0),
            ..Default::default()
        },
    );
    let (m, sim) = bring_up(&cfg, &sim_opts([100.0, 100.0, 30.0]));
    m.home(&[]).unwrap();
    m.move_to([Some(140.0), Some(60.0), Some(10.0)], 100.0)
        .unwrap();
    let before = at_rest(&m, &sim);
    let e = m.probe_point(60.0, 60.0).unwrap_err();
    assert!(matches!(e, MachineError::Probe(_)), "{e:?}");
    let t = e.to_string();
    assert!(t.contains("crosses the test kinematics' reach disc"), "{t}");
    assert_eq!(at_rest(&m, &sim), before);
    assert_eq!(m.homed(), [true; 3]);
    assert_eq!(m.state(), State::Ready);
    assert!(m.guard_stop().is_none());
    stop(m, sim);
}

// ------------------------------------------------------------ no position

/// Without a toolhead position status, `position` and telemetry show none
/// on every axis (never zero), and moves are refused with nothing sent;
/// with the position back the machine carries on where it was.
#[test]
fn no_position_shows_unknown_and_refuses_moves() {
    let sw = Switch::new();
    let cfg = ender(TestOptions {
        no_position: Some(sw.clone()),
        ..Default::default()
    });
    let (m, sim) = bring_up(&cfg, &sim_opts([100.0, 100.0, 30.0]));
    m.home(&[]).unwrap();
    m.move_to([Some(50.0), Some(60.0), Some(10.0)], 100.0)
        .unwrap();
    let before = at_rest(&m, &sim);
    let known = m.position();
    sw.set(true);
    assert_eq!(m.status().position, [None; 3]);
    assert_eq!(m.position().toolhead, [None; 3]);
    assert_eq!(m.telemetry_snapshot().0.motion.toolhead_mm, [None; 3]);
    assert!(m.mesh_readout().is_none());
    assert_eq!(m.homed(), [true; 3]);
    for e in [
        m.move_to([Some(70.0), None, None], 100.0).unwrap_err(),
        m.queue_move([Some(70.0), None, None], None, 100.0)
            .unwrap_err(),
    ] {
        assert!(matches!(e, MachineError::NoPosition), "{e:?}");
        assert!(e.to_string().contains("home first"), "{e}");
    }
    let e = m.probe_point(100.0, 100.0).unwrap_err();
    println!("{e}");
    assert!(
        matches!(&e, MachineError::Probe(t) if t.contains("no toolhead position")),
        "{e:?}"
    );
    assert_eq!(at_rest(&m, &sim), before);
    assert_eq!(m.state(), State::Ready);
    sw.set(false);
    assert_eq!(m.position(), known);
    m.move_to([Some(70.0), None, None], 100.0).unwrap();
    stop(m, sim);
}

/// The queue's stop while the kinematics has no position: the stop is
/// planned along the committed path (`stop_window` reads the last
/// committed move's end, not the motors), so it needs none; the machine
/// stays Ready with the motors at rest and status shows no position.
/// (`stop_window`'s other branch, nothing committed yet, reads the pose
/// and faults without one: not reachable, since a run is opened and its
/// first piece committed in one engine step; the report says so.)
#[test]
fn queue_stop_without_a_position_runs_on_the_planned_path() {
    let sw = Switch::new();
    let cfg = ender(TestOptions {
        no_position: Some(sw.clone()),
        ..Default::default()
    });
    let (m, sim) = bring_up(&cfg, &sim_opts([100.0, 100.0, 30.0]));
    m.home(&[]).unwrap();
    for i in 0..20 {
        let x = if i % 2 == 0 { 20.0 } else { 180.0 };
        m.queue_move([Some(x), Some(100.0), None], None, 200.0)
            .unwrap();
    }
    m.clock().sleep(Duration::from_millis(300));
    sw.set(true);
    m.stop_motion("test").unwrap();
    assert_eq!(m.state(), State::Ready);
    at_rest(&m, &sim);
    assert_eq!(m.status().position, [None; 3]);
    sw.set(false);
    let p = m.position().toolhead;
    assert!((20.0..=180.0).contains(&p[0].unwrap()), "{p:?}");
    stop(m, sim);
}

/// The travel guard stops a probing travel over a rising bed, and the
/// kinematics has no position for the motors at the trigger: the guard
/// cannot unhome, lift or report honestly, so it faults the machine
/// (motors stopped, devices halted) and keeps no guard stop record
/// (K-593 choice (b)).
#[test]
fn guard_stop_without_a_position_faults() {
    let base = config("ender3-skr-mini-eddy.kdl");
    let off = base.probe_xy_offset();
    let home = base.axis(Axis::Z).homing.clone().unwrap().xy.unwrap();
    let x = base
        .steppers
        .iter()
        .position(|s| s.drives == kiseki_config::Drives::Axis(kiseki_config::Role::X))
        .unwrap();
    // No position with the nozzle between X 55 and 150 (homing visits X 5
    // and the coil's X 117.5 + 40, the travel crosses the band).
    let cfg = nl(
        base,
        TestOptions {
            blind: vec![(x, 55.0, 150.0)],
            ..Default::default()
        },
    );
    let (m, sim) = bring_up(&cfg, &sim_opts([100.0, 100.0, 30.0]));
    m.home(&[]).unwrap();
    assert!(m.position().toolhead.iter().all(Option::is_some));
    let mut t = [0.0; 3];
    t[1] = 0.025;
    t[0] = -0.025 * home.0;
    sim.set_bed_tilt(t);
    sim.reset_min_nozzle_gap();
    let e = m.probe_point(50.0, home.1 - off.1).unwrap_err();
    println!("{e}");
    assert!(matches!(e, MachineError::Faulted(_)), "{e:?}");
    assert!(e.to_string().contains("no toolhead position"), "{e}");
    assert!(matches!(m.state(), State::Faulted(_)));
    assert!(sim.min_nozzle_gap() > 0.5);
    at_rest(&m, &sim);
    // Choice (b): no record for clients.
    assert!(m.guard_stop().is_none());
    assert_eq!(m.status().position, [None; 3]);
    stop(m, sim);
}

/// The switch probe's descent triggers where the kinematics has no
/// position (Z motors below 0; the nozzle ends about 0.2 mm into the
/// simulated bed). Decision (a), 2026-12-09: the machine faults, as the
/// travel guard does: every device halted, every axis unhomed, no step
/// after the stop, nothing left armed, and the message says the stop
/// happened and the position is unknown (never "home first" with the axes
/// shown homed). Before the decision the machine stayed Ready and homed,
/// and a `G28` from there drove the nozzle another 1 mm into the bed (the
/// review's experiment): with the fault a `home` is refused until the
/// fault is cleared, and the nozzle does not go deeper.
#[test]
fn switch_probe_trigger_without_a_position_faults() {
    let base = config("trident-manta-ebb36.kdl");
    let zs: Vec<usize> = (0..base.steppers.len())
        .filter(|&i| base.steppers[i].drives == kiseki_config::Drives::Axis(kiseki_config::Role::Z))
        .collect();
    let cfg = nl(
        base,
        TestOptions {
            blind: zs.iter().map(|&i| (i, f64::NEG_INFINITY, -0.1)).collect(),
            ..Default::default()
        },
    );
    // The bed lower toward +X: a descent at X 250 triggers below Z 0.
    let so = SimOptions {
        bed_tilt: [-0.3, 0.004, 0.0],
        ..sim_opts([150.0, 150.0, 50.0])
    };
    let (m, sim) = bring_up(&cfg, &so);
    m.home(&[]).unwrap();
    let e = m.probe_point(250.0, 150.0).unwrap_err();
    println!("{e}");
    assert!(matches!(e, MachineError::Faulted(_)), "{e:?}");
    let t = e.to_string();
    assert!(
        t.contains("the probe triggered") && t.contains("no toolhead position"),
        "{t}"
    );
    assert!(!t.contains("home first"), "{t}");
    assert!(matches!(m.state(), State::Faulted(_)), "{:?}", m.state());
    assert_eq!(m.homed(), [false; 3]);
    let stopped = at_rest(&m, &sim);
    assert_eq!(m.status().position, [None; 3]);
    assert_eq!(
        m.leftover_stop_state().1,
        0,
        "a relay route stays installed"
    );
    assert!(
        m.leftover_stop_state().0.iter().flatten().all(|&n| n == 0),
        "a stop group stays armed: {:?}",
        m.leftover_stop_state()
    );
    let gap = sim.nozzle_gap().unwrap();
    assert!(gap < 0.0, "the nozzle stopped in the bed: gap {gap}");
    // A `G28` from here (the review's experiment) moves nothing.
    sim.reset_min_nozzle_gap();
    assert!(m.home(&[]).is_err());
    assert_eq!(at_rest(&m, &sim), stopped);
    assert!(
        sim.min_nozzle_gap() >= gap - 1e-9,
        "{}",
        sim.min_nozzle_gap()
    );
    stop(m, sim);
}

// ---------------------------------------------------------------- homing

/// Every motor's driver registers on device 0 (GCONF, IHOLD_IRUN,
/// TCOOLTHRS, SGTHRS, CHOPCONF).
fn tmc(sim: &SimPrinter) -> Vec<(u32, u32, u32, u32, u32)> {
    let t = sim.device(0).tmc();
    let t = t.lock().unwrap();
    t.chips
        .iter()
        .map(|c| {
            (
                c.raw(0x00),
                c.raw(0x10),
                c.raw(0x14),
                c.raw(0x40),
                c.raw(0x6C),
            )
        })
        .collect()
}

fn motors_of(cfg: &PrinterConfig, axis: Axis) -> Vec<usize> {
    use kiseki_config::kinematics::KinematicsModel as _;
    kiseki_config::kinematics::Kinematics::from_config(cfg)
        .unwrap()
        .axis_motors(axis)
        .to_vec()
}

/// No toolhead position while any X, Y or Z motor's travel is below 1 mm:
/// with homing at the minimum (travel starts at 0, homing moves it below
/// and the reference and retract above) there is none until every axis
/// is homed.
fn until_homed(cfg: &PrinterConfig) -> Vec<(usize, f64, f64)> {
    let mut v: Vec<usize> = Axis::ALL.iter().flat_map(|&a| motors_of(cfg, a)).collect();
    v.sort_unstable();
    v.dedup();
    v.into_iter().map(|i| (i, f64::NEG_INFINITY, 1.0)).collect()
}

/// The Trident as a cartesian printer (belt-b drives X, belt-a Y), so its
/// sensorless X and Y have motors that move only their axis.
fn trident_cartesian(test: &str) -> String {
    let t =
        std::fs::read_to_string(root().join("configs/printers/trident-manta-ebb36.kdl")).unwrap();
    let e = t
        .replace("kinematics \"corexy\"", "kinematics \"cartesian\"")
        .replace("    a \"belt-b\"", "    x \"belt-b\"")
        .replace("    b \"belt-a\"", "    y \"belt-a\"");
    assert_eq!(e.matches("x \"belt-b\"").count(), 1, "{test}");
    e
}

fn summary(r: &[HomingReport]) -> Vec<(Axis, f64)> {
    r.iter().map(|h| (h.axis, h.correction)).collect()
}

/// A `Motors` homing axis: `home` with several axes refuses before the
/// first one moves; `STALLGUARD_TUNE` and Z tilt (which homes Z again)
/// refuse up front. Nothing armed, energised or moved; homed flags kept.
#[test]
fn motors_homing_axis_is_refused_before_anything() {
    let cfg = nl(
        config("trident-manta-ebb36.kdl"),
        TestOptions {
            motors_homing: [false, true, true],
            ..Default::default()
        },
    );
    let (m, sim) = bring_up(&cfg, &sim_opts([150.0, 150.0, 50.0]));
    let regs = tmc(&sim);
    for axes in [vec![], vec![Axis::X, Axis::Y], vec![Axis::Z]] {
        let e = m.home(&axes).unwrap_err();
        refused(&e, "by homing its motors in motor space");
        assert!(!e.to_string().contains("home first"), "{e}");
    }
    assert!(sim.motor_steps().iter().all(|&s| s == 0));
    assert_eq!(tmc(&sim), regs);
    assert_eq!(m.homed(), [false; 3]);
    // X homes (PerAxis); then STALLGUARD_TUNE on Y and Z tilt are refused.
    m.home(&[Axis::X]).unwrap();
    let before = at_rest(&m, &sim);
    let regs = tmc(&sim);
    let e = m.stall_tune(Axis::Y, None).unwrap_err();
    refused(
        &e,
        "homing Y: this kinematics establishes Y by homing its motors",
    );
    assert_eq!(at_rest(&m, &sim), before);
    assert_eq!(tmc(&sim), regs);
    assert_eq!(m.homed(), [true, false, false]);
    assert_eq!(m.state(), State::Ready);
    stop(m, sim);
    // Z tilt with a `Motors` Z on a homed printer (Z homed while its
    // homing was `PerAxis`): refused up front with its Z tilt error.
    let sw = Switch::new();
    let z = nl(
        config("trident-manta-ebb36.kdl"),
        TestOptions {
            motors_homing: [false, false, true],
            gate: Some(sw.clone()),
            ..Default::default()
        },
    );
    let (m, sim) = bring_up(&z, &sim_opts([150.0, 150.0, 50.0]));
    m.home(&[]).unwrap();
    sw.set(true);
    let before = at_rest(&m, &sim);
    let regs = tmc(&sim);
    let e = m.z_tilt_adjust(&mut |_| {}).unwrap_err();
    println!("{e}");
    assert!(
        matches!(&e, MachineError::ZTilt(t) if t.contains("motor space")),
        "{e:?}"
    );
    assert_eq!(at_rest(&m, &sim), before);
    assert_eq!(tmc(&sim), regs);
    assert_eq!(m.homed(), [true; 3]);
    assert_eq!(m.state(), State::Ready);
    stop(m, sim);
}

/// No position until every axis is homed: switch homing of axes whose
/// motors move only them completes with the same steps and positions as
/// the linear kinematics, every correction reported as 0; re-homing (the
/// bounded back-off of a homed axis) with the position taken away does
/// too.
#[test]
fn switch_homing_without_a_position() {
    let lin = config_text("kin-nl-switch", &ender_z_switch());
    let sw = Switch::new();
    let cfg = nl(
        lin.clone(),
        TestOptions {
            blind: until_homed(&lin),
            no_position: Some(sw.clone()),
            ..Default::default()
        },
    );
    let run = |cfg: &PrinterConfig, sw: Option<&Switch>| {
        let (m, sim) = bring_up(cfg, &sim_opts([100.0, 100.0, 30.0]));
        let r = summary(&m.home(&[]).unwrap());
        let first = (at_rest(&m, &sim), m.position().toolhead);
        m.move_to([Some(50.0), Some(60.0), Some(10.0)], 100.0)
            .unwrap();
        if let Some(s) = sw {
            s.set(true);
        }
        let r2 = summary(&m.home(&[]).unwrap());
        if let Some(s) = sw {
            s.set(false);
        }
        let second = (at_rest(&m, &sim), m.position().toolhead);
        assert_eq!(m.homed(), [true; 3]);
        assert_eq!(m.state(), State::Ready);
        stop(m, sim);
        (r, first, r2, second)
    };
    let (r_lin, a_lin, r2_lin, b_lin) = run(&lin, None);
    let (r, a, r2, b) = run(&cfg, Some(&sw));
    assert_eq!(a, a_lin);
    assert_eq!(b, b_lin);
    assert!(r.iter().chain(&r2).all(|&(_, c)| c == 0.0), "{r:?} {r2:?}");
    assert_eq!(r.len(), r_lin.len());
    assert_eq!(r2.len(), r2_lin.len());
}

/// Sensorless homing of axes whose motors move only them (the Trident as
/// a cartesian printer) with no position while X and Y home (the switch;
/// Z homes at its `xy-position` afterwards, with the position back):
/// completes as with the linear kinematics, the drivers restored;
/// `STALLGUARD_TUNE` with the position taken away reads the referenced
/// coordinate for its limit check and moves the same.
#[test]
fn sensorless_homing_without_a_position() {
    let lin = config_text("kin-nl-sensorless", &trident_cartesian("kin-nl-sensorless"));
    let sw = Switch::new();
    let cfg = nl(
        lin.clone(),
        TestOptions {
            no_position: Some(sw.clone()),
            ..Default::default()
        },
    );
    let run = |cfg: &PrinterConfig, sw: Option<&Switch>| {
        let set = |v: bool| {
            if let Some(s) = sw {
                s.set(v);
            }
        };
        let (m, sim) = bring_up(cfg, &sim_opts([150.0, 150.0, 50.0]));
        let regs = tmc(&sim);
        set(true);
        let r = summary(&m.home(&[Axis::X, Axis::Y]).unwrap());
        set(false);
        assert_eq!(tmc(&sim), regs, "drivers restored");
        m.home(&[Axis::Z]).unwrap();
        let homed = (at_rest(&m, &sim), m.position().toolhead);
        set(true);
        let t = m.stall_tune(Axis::X, Some(20.0)).unwrap();
        let far = m.stall_tune(Axis::X, Some(400.0)).unwrap_err();
        set(false);
        assert_eq!(tmc(&sim), regs, "drivers restored");
        let tuned = (at_rest(&m, &sim), m.position().toolhead, t.moved);
        stop(m, sim);
        (r, homed, tuned, far.to_string())
    };
    let (r_lin, a_lin, t_lin, far_lin) = run(&lin, None);
    let (r, a, t, far) = run(&cfg, Some(&sw));
    assert_eq!(a, a_lin);
    assert_eq!(t, t_lin);
    assert_eq!(far, far_lin);
    assert!(r.iter().all(|&(_, c)| c == 0.0), "{r:?}");
    assert_eq!(r.len(), r_lin.len());
}

/// CoreXY belts (a motor that moves X and Y) with no position until every
/// axis is homed: X's reference cannot be set without a toolhead at the
/// trigger. A homing error naming the belt (never "home first"), every
/// axis unhomed, motors at rest, the sensorless drivers restored, Ready.
#[test]
fn coupled_homing_without_a_position_is_a_homing_error() {
    let lin = config("trident-manta-ebb36.kdl");
    let cfg = nl(
        lin.clone(),
        TestOptions {
            blind: until_homed(&lin),
            ..Default::default()
        },
    );
    let (m, sim) = bring_up(&cfg, &sim_opts([150.0, 150.0, 50.0]));
    let regs = tmc(&sim);
    let e = m.home(&[]).unwrap_err();
    println!("{e}");
    let MachineError::Homing { axis, msg } = &e else {
        panic!("{e:?}")
    };
    assert_eq!(*axis, Axis::X);
    assert!(msg.contains("also moves another axis"), "{msg}");
    assert!(!e.to_string().contains("home first"), "{e}");
    at_rest(&m, &sim);
    assert_eq!(tmc(&sim), regs);
    assert_eq!(m.homed(), [false; 3]);
    assert_eq!(m.state(), State::Ready);
    stop(m, sim);
}

/// KNOWN DEFECT, pinned until K-613 is built (do not read this as the
/// wanted behaviour). Homing asks `check_move` about toolhead positions
/// whose unhomed axes carry the motor counters' values, not where the
/// toolhead is: with a reach disc of radius 150 around the bed centre
/// (the toolhead starts at its centre, X/Y 117.5) X's retract is checked
/// as the line X0 Y0 -> X5 Y0, a Y 0 the toolhead never had, and `G28`
/// fails after X moved. K-613 proposes reach checks only on fully homed
/// positions and motor-space homing stages until then; when it lands,
/// this test changes to expect the homing to complete.
#[test]
fn homing_reach_check_on_unhomed_coordinates_known_defect() {
    let cfg = ender(TestOptions {
        reach: disc(150.0),
        ..Default::default()
    });
    let (m, sim) = bring_up(&cfg, &sim_opts([117.5, 117.5, 30.0]));
    let e = m.home(&[]).unwrap_err();
    println!("{e}");
    let t = e.to_string();
    assert!(
        matches!(e, MachineError::Homing { axis: Axis::X, .. }),
        "{e:?}"
    );
    assert!(
        t.contains("X0 Y0 -> X5 Y0") && t.contains("reach disc"),
        "{t}"
    );
    assert!(t.contains("after the axis had moved"), "{t}");
    assert_eq!(m.homed(), [false; 3]);
    assert_eq!(m.state(), State::Ready);
    at_rest(&m, &sim);
    stop(m, sim);
}

/// The documented limit (K-593 choice (c)): eddy Z homing behind X and Y
/// that give a position only once Z is homed too. `G28` homes X and Y,
/// then Z's validation refuses (`NO_POSITION_FOR_HOMING`, the eddy probe
/// needs a known X/Y): Z never moved, every axis unhomed, Ready.
#[test]
fn eddy_z_homing_without_a_position_is_refused_after_x_and_y() {
    // Its position comes back above a Z that the hop would reach.
    let lin = no_z_hop(config("ender3-skr-mini-test-fixture.kdl"));
    let cfg = nl(
        lin.clone(),
        TestOptions {
            blind: until_homed(&lin),
            ..Default::default()
        },
    );
    let (m, sim) = bring_up(&cfg, &sim_opts([100.0, 100.0, 30.0]));
    let e = m.home(&[]).unwrap_err();
    println!("{e}");
    let MachineError::Homing { axis, msg } = &e else {
        panic!("{e:?}")
    };
    assert_eq!(*axis, Axis::Z);
    assert!(msg.contains("the eddy probe homes at a known X/Y"), "{msg}");
    assert!(!e.to_string().contains("home first"), "{e}");
    let steps = at_rest(&m, &sim);
    let z = motors_of(&lin, Axis::Z)[0];
    assert_eq!(steps[z], 0, "Z moved");
    assert!(steps[0] != 0 && steps[1] != 0, "X and Y homed first");
    assert_eq!(m.homed(), [false; 3]);
    assert_eq!(m.state(), State::Ready);
    stop(m, sim);
}

// ------------------------------------------------------------------ Z tilt

fn trident_eddy() -> PrinterConfig {
    let mut o = opts();
    o.include_dirs.push(root().join("configs/sim"));
    kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(root().join("configs/sim/trident-eddy.kdl"), &o).unwrap(),
    )
}

/// Z tilt's eddy re-homing after its corrections reads the toolhead to
/// shift the Z reference: with none (taken away once the last probing
/// pass is within tolerance) Z is left not homed and the error is Z
/// tilt's, listing the corrections applied (the K-590 must-fix, now
/// pinned). X and Y stay homed, Ready, motors at rest.
#[test]
fn z_tilt_eddy_rehome_without_a_position_leaves_z_unhomed() {
    let sw = Switch::new();
    let lin = trident_eddy();
    let tol = lin.z_tilt.as_ref().unwrap().tolerance;
    let cfg = nl(
        lin,
        TestOptions {
            no_position: Some(sw.clone()),
            ..Default::default()
        },
    );
    let so = SimOptions {
        bed_tilt: [0.0, 0.0025, -0.002],
        ..sim_opts([150.0, 150.0, 30.0])
    };
    let (m, sim) = bring_up(&cfg, &so);
    m.home(&[]).unwrap();
    let mut corrected = 0;
    let e = m
        .z_tilt_adjust(&mut |ev| match ev {
            ZTiltEvent::Corrected { .. } => corrected += 1,
            ZTiltEvent::Probed { round, spread, .. } if *round > 0 && *spread <= tol => {
                sw.set(true)
            }
            _ => {}
        })
        .unwrap_err();
    sw.set(false);
    println!("{e}");
    assert!(corrected > 0);
    let MachineError::ZTilt(t) = &e else {
        panic!("{e:?}")
    };
    assert!(
        t.contains("no toolhead position") && t.contains("Z is not homed"),
        "{t}"
    );
    assert_eq!(m.homed(), [true, true, false]);
    assert_eq!(m.state(), State::Ready);
    at_rest(&m, &sim);
    stop(m, sim);
}

/// The eddy probe calibration sweep sets Z here (`set_axis_here`) before
/// it sweeps: a Z motor without a constant Z share (installed past
/// validation, gated so the printer homes first) has no share to set it
/// with, so `accept` is refused before anything moves or any motor's
/// reference changes, the session is over, and Z stays not homed (`start`
/// unhomed it; the sweep's failure path keeps it so); X and Y stay homed,
/// Ready, motors at rest.
#[test]
fn eddy_calibration_sweep_without_a_constant_share_leaves_z_unhomed() {
    let text =
        std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
            .unwrap();
    let sw = Switch::new();
    let cfg = nl(
        config_text("kin-nl-eddy-cal", &text),
        TestOptions {
            varying: [false, false, true],
            gate: Some(sw.clone()),
            ..Default::default()
        },
    );
    let (m, sim) = bring_up(&cfg, &sim_opts([100.0, 100.0, 30.0]));
    m.home(&[]).unwrap();
    m.eddy_probe_calibrate_start().unwrap();
    assert_eq!(m.homed(), [true, true, false]);
    let before = at_rest(&m, &sim);
    let pos = m.position();
    sw.set(true);
    let e = m.eddy_probe_calibrate_accept().unwrap_err();
    println!("{e}");
    refused(&e, "setting Z: stepper");
    assert!(e.to_string().contains("no constant share along Z"), "{e}");
    assert_eq!(at_rest(&m, &sim), before);
    assert_eq!(m.position(), pos, "a motor's reference changed");
    assert_eq!(m.homed(), [true, true, false]);
    assert_eq!(m.state(), State::Ready);
    // The session is over: a second accept has none.
    let e = m.eddy_probe_calibrate_accept().unwrap_err();
    refused(&e, "no calibration session");
    stop(m, sim);
}

// ------------------------------------------------------------------ shares

/// No constant share along X (installed past validation, which refuses
/// it for a homing axis): homing X, `force_move` along X and a Z tilt
/// whose Z motors lack one are refused before anything moves (homed flags
/// kept); with no constant share for the stall stepper `STALLGUARD_TUNE`
/// is refused and the drivers stay as they were.
#[test]
fn moves_without_a_constant_share_are_refused_before_moving() {
    let cfg = ender(TestOptions {
        varying: [true, false, false],
        ..Default::default()
    });
    let (m, sim) = bring_up(&cfg, &sim_opts([100.0, 100.0, 30.0]));
    let e = m.home(&[Axis::X]).unwrap_err();
    println!("home X: {e}");
    assert!(sim.motor_steps().iter().all(|&s| s == 0), "homing moved");
    assert_eq!(m.homed(), [false; 3]);
    m.home(&[Axis::Y]).unwrap();
    let before = at_rest(&m, &sim);
    let e = m
        .force_move([Some(5.0), None, None], Some(10.0))
        .unwrap_err();
    println!("force_move X: {e}");
    assert!(matches!(e, MachineError::Refused(_)), "{e:?}");
    assert_eq!(at_rest(&m, &sim), before);
    assert_eq!(m.homed(), [false, true, false]);
    // Along Y (its share is constant) it runs.
    m.force_move([None, Some(5.0), None], Some(10.0)).unwrap();
    assert_eq!(m.state(), State::Ready);
    stop(m, sim);

    // The stall move: no constant share for belt-b along X.
    let cfg = nl(
        config("trident-manta-ebb36.kdl"),
        TestOptions {
            varying: [true, false, false],
            ..Default::default()
        },
    );
    let (m, sim) = bring_up(&cfg, &sim_opts([150.0, 150.0, 50.0]));
    let regs = tmc(&sim);
    let e = m.stall_tune(Axis::X, Some(20.0)).unwrap_err();
    println!("stall tune X: {e}");
    assert!(sim.motor_steps().iter().all(|&s| s == 0));
    assert_eq!(tmc(&sim), regs);
    assert_eq!(m.state(), State::Ready);
    stop(m, sim);
}

/// Z tilt with no constant Z share (Z homed while it had one; the eddy
/// Trident, whose probing needs no triggered Z descent): the probing pass
/// runs, then the first correction is refused before it moves (speed 0,
/// refused by the planner): Z tilt's error, Ready, motors at rest, no Z
/// motor moved apart. (With the switch probe the first probe descent is
/// refused the same way, before the corrections.)
#[test]
fn z_tilt_correction_without_a_constant_share_is_refused() {
    let sw = Switch::new();
    let lin = trident_eddy();
    let zs = motors_of(&lin, Axis::Z);
    let cfg = nl(
        lin,
        TestOptions {
            varying: [false, false, true],
            gate: Some(sw.clone()),
            ..Default::default()
        },
    );
    let so = SimOptions {
        bed_tilt: [0.0, 0.0025, -0.002],
        ..sim_opts([150.0, 150.0, 50.0])
    };
    let (m, sim) = bring_up(&cfg, &so);
    m.home(&[]).unwrap();
    sw.set(true);
    let mut corrected = 0;
    let mut probed_at = None;
    let e = m
        .z_tilt_adjust(&mut |ev| match ev {
            ZTiltEvent::Corrected { .. } => corrected += 1,
            ZTiltEvent::Probed { .. } => probed_at = Some(sim.motor_steps()),
            _ => {}
        })
        .unwrap_err();
    println!("{e}");
    assert_eq!(corrected, 0);
    assert!(matches!(e, MachineError::ZTilt(_)), "{e:?}");
    let steps = at_rest(&m, &sim);
    let probed = probed_at.unwrap();
    let z0 = probed[zs[0]];
    assert!(
        zs.iter()
            .all(|&i| steps[i] - probed[i] == steps[zs[0]] - z0),
        "Z motors moved apart: {probed:?} -> {steps:?}"
    );
    assert_eq!(m.homed(), [true; 3]);
    assert_eq!(m.state(), State::Ready);
    stop(m, sim);
}

/// `share_along` bounds with `lo != hi` (here 0.5 and 1.5 per mm of X):
/// a queued move's stepper `max-accel` (`move_spec`) binds on the larger
/// magnitude, and a single move's step cap (`limits` along the move) binds
/// on the wider share.
#[test]
fn wider_shares_bind_on_the_larger_magnitude() {
    let limits = |spread: f64| {
        let mut base = config("ender3-skr-mini-test-fixture.kdl");
        base.steppers[0].max_accel = Some(300.0);
        let cfg = nl(
            base,
            TestOptions {
                spread,
                ..Default::default()
            },
        );
        let (m, sim) = bring_up(&cfg, &sim_opts([100.0, 100.0, 30.0]));
        m.home(&[]).unwrap();
        m.queue_move([Some(150.0), None, None], None, 100.0)
            .unwrap();
        let q = m.last_queued_limits().unwrap();
        m.wait_idle().unwrap();
        m.move_to([Some(20.0), None, None], 400.0).unwrap();
        let single = m
            .move_to([Some(220.0), None, None], 400.0)
            .unwrap()
            .duration;
        stop(m, sim);
        (q.1, single)
    };
    let (a1, t1) = limits(0.0);
    let (a2, _) = limits(0.5);
    assert!((a1 - 300.0).abs() < 1e-9, "{a1}");
    assert!(
        (a2 - 200.0).abs() < 1e-9,
        "{a2}: not on the larger magnitude 1.5"
    );
    let (_, t3) = limits(30.0);
    assert!(
        t3 > 2.0 * t1,
        "{t1} s -> {t3} s: the step cap on share 31 did not bind"
    );
}

/// The sensorless drivers' TCOOLTHRS comes from the stall stepper's
/// constant share along its homing axis (the exact share of the homing
/// move), not from `worst_axis_share` (an upper bound over the
/// workspace): a worst share stated more than twice the true one
/// (`STALL_ENABLE_FRACTION` 0.5) used to put the enable speed above the
/// homing speed, and X homing ran its whole approach into the frame with
/// StallGuard off (K-593 review finding 3). The registers are the same
/// for any `worst_extra`, and X homes by its stall.
#[test]
fn stall_threshold_follows_the_homing_share() {
    let run = |extra: f64| {
        let cfg = nl(
            config("trident-manta-ebb36.kdl"),
            TestOptions {
                worst_extra: extra,
                ..Default::default()
            },
        );
        let (m, sim) = bring_up(&cfg, &sim_opts([150.0, 150.0, 50.0]));
        let r: Vec<u32> = tmc(&sim).iter().map(|c| c.2).collect();
        let h = m.home(&[Axis::X]);
        println!("worst_extra {extra}: {h:?}");
        let h = h.unwrap();
        assert_eq!(summary(&h).len(), 1);
        assert_eq!(m.homed(), [true, false, false]);
        assert_eq!(m.state(), State::Ready);
        stop(m, sim);
        r
    };
    let a = run(0.0);
    assert!(a.iter().any(|&v| v > 0));
    for extra in [0.9, 1.5, 3.0] {
        assert_eq!(run(extra), a, "worst_extra {extra} changed TCOOLTHRS");
    }
    // A stall stepper with no constant share along its homing axis
    // (refused at config load; installed past it here): TCOOLTHRS 0, DIAG
    // off, and its homing is refused before it moves
    // (`sensorless_homing_refused_when_bring_up_left_detection_off`).
    let nonzero = |varying: bool| {
        let cfg = nl(
            config("trident-manta-ebb36.kdl"),
            TestOptions {
                varying: [varying, false, false],
                ..Default::default()
            },
        );
        let (m, sim) = bring_up(&cfg, &sim_opts([150.0, 150.0, 50.0]));
        let n = tmc(&sim).iter().filter(|c| c.2 > 0).count();
        stop(m, sim);
        n
    };
    assert_eq!(nonzero(true) + 1, nonzero(false));
}

/// Bring-up wrote TCOOLTHRS 0 (stall detection off) for the X stall
/// stepper, which had no constant X share then; afterwards the share
/// exists (the `gate` switch cleared). Sensorless homing (`home X`, G28)
/// and `STALLGUARD_TUNE` are refused on bring-up's record, before any
/// driver is switched and before anything moves: zero steps, the drivers'
/// registers unchanged, nothing homed, Ready (K-593 delta review finding
/// 1: the approach used to run its whole length into the frame with
/// detection off). Without the gate flip the same refusal (the share is
/// missing at homing time too).
#[test]
fn sensorless_homing_refused_when_bring_up_left_detection_off() {
    for flip in [true, false] {
        let sw = Switch::new();
        sw.set(true);
        let cfg = nl(
            config("trident-manta-ebb36.kdl"),
            TestOptions {
                varying: [true, false, false],
                gate: Some(sw.clone()),
                ..Default::default()
            },
        );
        let (m, sim) = bring_up(&cfg, &sim_opts([150.0, 150.0, 50.0]));
        let regs = tmc(&sim);
        assert!(
            regs.iter().any(|c| c.2 == 0) && regs.iter().any(|c| c.2 > 0),
            "{regs:?}"
        );
        if flip {
            sw.set(false);
        }
        for call in 0..3 {
            let e = match call {
                0 => m.home(&[Axis::X]).err(),
                1 => m.home(&[]).err(),
                _ => m.stall_tune(Axis::X, Some(20.0)).err(),
            };
            let e = e.expect("not refused");
            println!("flip {flip}: {e}");
            if flip || call < 2 {
                refused(&e, "stall detection is off on stepper `");
            } else {
                // Without the flip `STALLGUARD_TUNE` is refused earlier,
                // on the missing share itself.
                assert!(matches!(e, MachineError::Refused(_)), "{e:?}");
            }
            assert!(sim.motor_steps().iter().all(|&s| s == 0), "moved");
            assert_eq!(tmc(&sim), regs, "a driver was switched");
            assert_eq!(m.homed(), [false; 3]);
            assert_eq!(m.state(), State::Ready);
        }
        stop(m, sim);
    }
}

// ------------------------------------------- slice 4 delta review notes

/// Z motors that stand apart after the reference (z-front-left, the first
/// Z motor, with a coarse microstep of 0.05 mm: its stop past the trigger
/// rounds to its own microsteps, the others' to 1/3200 mm) and no
/// toolhead position at the
/// retract: each motor goes to its
/// own target, so every one ends within half of its own microstep of the
/// retract height. (No position only below Z -0.05: the travel counts
/// from 0 before homing, the trigger is at -0.2.)
#[test]
fn retract_without_a_position_sends_each_motor_to_its_target() {
    let t =
        std::fs::read_to_string(root().join("configs/printers/trident-manta-ebb36.kdl")).unwrap();
    let first = "stepper \"z-front-left\" motor=\"main:M3\" {\n    rotation-distance 4\n    microsteps 64\n";
    assert!(t.contains(first));
    // Unequal Z motors: no motor group (`group=#false`, K-840).
    let role = "z \"z-front-left\" \"z-rear\" \"z-front-right\"\n";
    assert!(t.contains(role));
    let lin = config_text(
        "kin-nl-apart",
        &t.replace(
            first,
            "stepper \"z-front-left\" motor=\"main:M3\" {\n    rotation-distance 20\n    microsteps 2\n",
        )
        .replace(role, "z \"z-front-left\" \"z-rear\" \"z-front-right\" group=#false\n"),
    );
    let zs = motors_of(&lin, Axis::Z);
    let h = lin.axis(Axis::Z).homing.clone().unwrap();
    let want = h.position + h.retract;
    let cfg = nl(
        lin.clone(),
        TestOptions {
            blind: zs.iter().map(|&i| (i, f64::NEG_INFINITY, -0.05)).collect(),
            ..Default::default()
        },
    );
    let (m, sim) = bring_up(&cfg, &sim_opts([150.0, 150.0, 50.0]));
    for round in 0..3 {
        if round == 0 {
            m.home(&[]).unwrap();
        } else {
            m.home(&[Axis::Z]).unwrap();
        }
        at_rest(&m, &sim);
        let p = m.position();
        for &i in &zs {
            let us = 1.0 / spm_of(&lin, i);
            let mm = p.motors[i].mm;
            assert!(
                (mm - want).abs() <= 0.5 * us + 1e-9,
                "round {round}: {} at {mm}, want {want} within {}",
                lin.steppers[i].name,
                0.5 * us
            );
        }
    }
    assert_eq!(m.homed(), [true; 3]);
    stop(m, sim);
}

fn spm_of(cfg: &PrinterConfig, i: usize) -> f64 {
    cfg.steppers[i].steps_per_mm()
}

/// The retract between the fast and the slow approach goes to the same
/// target as the final retract (`position - dir * retract`), which
/// homing's validation checks against the axis limits before anything
/// moves; the mid-retract's own limit check (the axis counted as homed)
/// is a backstop no config reaches (slice 4 delta review, note 2). An
/// endstop `position` so near the far end that the retract would leave
/// the limits: refused, nothing moved, the axis not homed. The same on
/// the linear kinematics.
#[test]
fn retract_outside_the_limits_is_refused_before_homing_moves() {
    let t = ender_z_switch();
    // X homes to its minimum with `retract 5`: with the endstop at 232 of
    // 0..235 the retract to 237 leaves the limits.
    let x = "axis \"x\" {\n    position-min 0\n    position-max 235\n";
    assert!(t.contains(x));
    let i = t.find(x).unwrap();
    let j = i + t[i..].find("    homing {").unwrap() + "    homing {".len();
    let edited = format!("{}\n        position 232{}", &t[..j], &t[j..]);
    for kin in [false, true] {
        let mut cfg = config_text("kin-nl-midretract", &edited);
        if kin {
            install(&mut cfg, TestOptions::default());
        }
        assert_eq!(cfg.axis(Axis::X).homing.clone().unwrap().position, 232.0);
        let (m, sim) = bring_up(&cfg, &sim_opts([100.0, 100.0, 30.0]));
        let e = m.home(&[Axis::X]).unwrap_err();
        refused(
            &e,
            "homing X: the retract target 237 is outside the axis limits 0..235",
        );
        assert!(at_rest(&m, &sim).iter().all(|&s| s == 0));
        assert_eq!(m.homed(), [false; 3]);
        assert_eq!(m.state(), State::Ready);
        stop(m, sim);
    }
}

/// The texts of the slice 4 delta review's note 3: `STALLGUARD_TUNE` on a
/// coupled axis without a position does not say "homing"; eddy Z homing
/// refused after X and Y does not name the axis twice, nor motor-space
/// homing.
#[test]
fn no_position_homing_texts() {
    let sw = Switch::new();
    let cfg = nl(
        config("trident-manta-ebb36.kdl"),
        TestOptions {
            no_position: Some(sw.clone()),
            ..Default::default()
        },
    );
    let (m, sim) = bring_up(&cfg, &sim_opts([150.0, 150.0, 50.0]));
    m.home(&[]).unwrap();
    sw.set(true);
    let e = m.stall_tune(Axis::X, Some(20.0)).unwrap_err().to_string();
    sw.set(false);
    println!("{e}");
    assert!(e.contains("stallguard tune X: stepper `"), "{e}");
    assert!(!e.contains("homing"), "{e}");
    stop(m, sim);

    // Its position comes back above a Z that the hop would reach.
    let lin = no_z_hop(config("ender3-skr-mini-test-fixture.kdl"));
    let cfg = nl(
        lin.clone(),
        TestOptions {
            blind: until_homed(&lin),
            ..Default::default()
        },
    );
    let (m, sim) = bring_up(&cfg, &sim_opts([100.0, 100.0, 30.0]));
    let e = m.home(&[]).unwrap_err().to_string();
    assert!(
        e.starts_with("homing Z: the eddy probe homes at a known X/Y"),
        "{e}"
    );
    assert!(!e.contains("motor-space"), "{e}");
    stop(m, sim);
}

// -------------------------------------------------------------- bed mesh

/// Under a bed mesh a queued move is cut into pieces, each checked by
/// `move_spec`: a move whose later piece crosses the keep-out disc is
/// refused whole, nothing of its earlier pieces queued (the queue runs
/// exactly as without it) and the last queued direction (`last_dir`, the
/// next move's corner check) restored. The mesh readout is there with a position and
/// gone without one.
#[test]
fn mesh_piece_across_the_disc_refuses_the_whole_move() {
    let sw = Switch::new();
    let cfg = ender(TestOptions {
        reach: hole(60.0, 150.0, 10.0),
        no_position: Some(sw.clone()),
        ..Default::default()
    });
    let so = SimOptions {
        bed_tilt: [0.0, 0.002, -0.001],
        ..sim_opts([117.5, 117.5, 30.0])
    };
    let run = |offer: bool| {
        let (m, sim) = bring_up(&cfg, &so);
        m.home(&[]).unwrap();
        m.bed_mesh_calibrate(&mut |_| {}).unwrap();
        m.move_to([Some(30.0), Some(117.5), Some(5.0)], 100.0)
            .unwrap();
        m.move_to([None, Some(150.0), None], 100.0).unwrap();
        assert!(m.mesh_readout().is_some());
        sw.set(true);
        assert!(m.mesh_readout().is_none());
        sw.set(false);
        m.queue_move([Some(35.0), Some(150.0), None], None, 100.0)
            .unwrap();
        // +Y, beside the disc (x 35 < 50).
        m.queue_move([Some(35.0), Some(175.0), None], None, 100.0)
            .unwrap();
        if offer {
            let pose = m.queued_pose().unwrap();
            let dir = m.last_queued_dir();
            assert!(dir.is_some());
            // Its first piece (to the mesh line Y 166.25) is accepted, and
            // its direction, not the +Y of the move queued last, becomes
            // `last_dir` while the move is cut; the next piece crosses the
            // disc and is refused: the restore must put the +Y back.
            let e = m
                .queue_move([Some(80.0), Some(140.0), None], None, 100.0)
                .unwrap_err();
            refused(&e, "crosses the test kinematics' reach disc");
            assert_eq!(m.queued_pose().unwrap(), pose);
            assert_eq!(m.last_queued_dir(), dir, "last_dir not restored");
        }
        m.queue_move([Some(35.0), Some(120.0), None], None, 100.0)
            .unwrap();
        m.wait_idle().unwrap();
        let s = at_rest(&m, &sim);
        let p = m.position().toolhead.map(Option::unwrap);
        assert_eq!(m.state(), State::Ready);
        stop(m, sim);
        (s, p)
    };
    // The same steps; the toolhead to the eddy readings' noise between
    // two runs (the mesh and the Z reference are measured).
    let (a, pa) = run(true);
    let (b, pb) = run(false);
    assert_eq!(a, b);
    for i in 0..3 {
        assert!((pa[i] - pb[i]).abs() < 1e-4, "{pa:?} {pb:?}");
    }
}

/// The simulator's mechanics always has a toolhead: a kinematics without
/// an exact map and without a position for the simulated motors is a
/// broken test setup, and the simulator stops on it.
#[test]
#[should_panic(expected = "simulated printer: the kinematics has no toolhead position")]
fn sim_without_a_toolhead_panics() {
    let sw = Switch::new();
    let cfg = ender(TestOptions {
        warp: Some(0.5),
        no_position: Some(sw.clone()),
        ..Default::default()
    });
    let (sim, _links) = SimPrinter::spawn(&cfg, &sim_opts([100.0, 100.0, 30.0])).unwrap();
    let _ = sim.toolhead();
    sw.set(true);
    let _ = sim.toolhead();
}
