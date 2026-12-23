// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! End to end on the simulator: both example printers from their config
//! files, brought up, homed, moved; bring-up checks and fault injection.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_config::{Axis, LoadOptions, PrinterConfig};
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::*;
use std::path::{Path, PathBuf};
use std::time::Duration;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn config(name: &str) -> PrinterConfig {
    kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            root()
                .join(if name.starts_with("corexy") || name.starts_with("sovol") {
                    "configs/sim"
                } else {
                    "configs/printers"
                })
                .join(name),
            &LoadOptions {
                board_dirs: Vec::new(),
                ..Default::default()
            },
        )
        .unwrap(),
    )
}

fn sim_opts(start: [f64; 3]) -> SimOptions {
    SimOptions {
        clock: Some(kiseki_time::World::new(1)),
        start: Some(start),
        delay: vec![Duration::from_micros(300), Duration::from_micros(800)],
        ..SimOptions::default()
    }
}

fn bring_up(cfg: &PrinterConfig, so: &SimOptions) -> (Machine, SimPrinter) {
    let (sim, links) = SimPrinter::spawn(cfg, so).unwrap();
    let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
    assert_eq!(m.state(), State::Configured);
    m.enable().unwrap();
    assert_eq!(m.state(), State::Ready);
    (m, sim)
}

/// The host's toolhead is within one microstep of `t`.
fn near(m: &Machine, t: [f64; 3]) {
    let p = m.position().toolhead.map(|v| v.unwrap());
    for a in Axis::ALL {
        let one = 1.0 / spm(&m.config(), a) + 1e-9;
        assert!(
            (p[a.index()] - t[a.index()]).abs() <= one,
            "{a}: {p:?} vs {t:?}"
        );
    }
}

fn spm(cfg: &PrinterConfig, axis: Axis) -> f64 {
    cfg.steppers
        .iter()
        .find(|s| crate::common::role_moves(s.drives, axis))
        .unwrap()
        .steps_per_mm()
}

/// After a move to `t`: the simulated motors emitted exactly the
/// microsteps the host tracks, which are exactly the kinematic targets;
/// the host's toolhead is within half a microstep of `t`, and the physical
/// toolhead within `slack` mm (homing reference error) of the host's.
fn check_at(m: &Machine, sim: &SimPrinter, t: [f64; 3], slack: [f64; 3]) {
    let p = m.position();
    let host: Vec<i64> = p.motors.iter().map(|x| x.usteps).collect();
    assert_eq!(sim.motor_steps(), host, "simulated motors vs host tracking");
    assert_eq!(
        m.motor_targets(t).unwrap(),
        host,
        "host motors vs kinematic targets"
    );
    let phys = sim.toolhead();
    for a in Axis::ALL {
        let i = a.index();
        // The motor grid is offset by the (fractional) homing reference.
        let one = 1.0 / spm(&m.config(), a) + 1e-9;
        assert!(
            (p.toolhead[i].unwrap() - t[i]).abs() <= one,
            "{a}: host {} vs target {}",
            p.toolhead[i].unwrap(),
            t[i]
        );
        assert!(
            (phys[i] - p.toolhead[i].unwrap()).abs() <= slack[i],
            "{a}: physical {} vs host {} (slack {})",
            phys[i],
            p.toolhead[i].unwrap(),
            slack[i]
        );
    }
}

/// Home, and return per-axis slack: reported reference uncertainty plus
/// one microstep plus one motion tick of travel at the slow speed.
fn home_all(m: &Machine, sim: &SimPrinter) -> [f64; 3] {
    let reps = m.home(&[]).unwrap();
    assert_eq!(m.homed(), [true; 3]);
    let mut slack = [0.0; 3];
    for r in &reps {
        if let Some(pm) = &r.eddy_probe {
            // Probe homing (the Ender's Z): Z is set from a stationary
            // reading through the calibration (here the simulator's own
            // model): within 10 µm of the physical height.
            slack[r.axis.index()] = 0.010;
            println!("home {} with the probe: {pm}", r.axis);
            continue;
        }
        let slow = &r.approaches[1];
        let tick = 1.0 / 10_000.0; // one 0.5-scale motion tick (100 µs)
        slack[r.axis.index()] =
            slow.uncertainty + 1.0 / spm(&m.config(), r.axis) + slow.speed * tick;
        println!(
            "home {}: fast shift {:+.4} mm, slow shift {:+.4} mm, overshoot {:.4} mm, uncertainty {:.6} mm, latency {:?}",
            r.axis,
            r.approaches[0].shift,
            slow.shift,
            slow.overshoot,
            slow.uncertainty,
            slow.stop_latency
        );
    }
    // Every endstop closed in the simulation where the config says.
    let truths = sim.truths();
    for a in Axis::ALL {
        if m.config().axis(a).endstop.is_some() {
            assert!(truths.iter().filter(|t| t.axis == a).count() >= 2, "{a}");
        }
    }
    slack
}

fn square_and_diagonal(m: &Machine, sim: &SimPrinter, slack: [f64; 3], pts: &[[f64; 3]]) {
    for &t in pts {
        let r = m
            .move_to([Some(t[0]), Some(t[1]), Some(t[2])], 150.0)
            .unwrap();
        assert!(
            r.motors.iter().all(|x| x.3 <= 3),
            "order-2 phases: {:?}",
            r.motors
        );
        check_at(m, sim, t, slack);
    }
}

#[test]
fn cartesian_end_to_end() {
    let cfg = config("ender3-skr-mini-test-fixture.kdl");
    let (m, sim) = bring_up(&cfg, &sim_opts([30.0, 25.0, 4.0]));
    // Not homed: refused, nothing moved.
    match m.move_to([Some(10.0), None, None], 50.0) {
        Err(MachineError::NotHomed { axes }) => assert_eq!(axes, "X"),
        r => panic!("{r:?}"),
    }
    let slack = home_all(&m, &sim);
    // After homing X and Y retracted from their endstops, then went to
    // the Z `xy-position`; Z ended at home-trigger-height 2 + retract 2.
    near(&m, [117.5, 117.5, 4.0]);
    square_and_diagonal(
        &m,
        &sim,
        slack,
        &[
            [50.0, 50.0, 5.0],
            [150.0, 50.0, 5.0],
            [150.0, 150.0, 5.0],
            [50.0, 150.0, 5.0],
            [50.0, 50.0, 5.0],
            [200.0, 180.0, 10.0],
            [10.0, 12.5, 0.5],
        ],
    );
    match m.move_to([Some(300.0), None, None], 50.0) {
        Err(MachineError::OutOfLimits { axis: Axis::X, .. }) => {}
        r => panic!("{r:?}"),
    }
    m.disable().unwrap();
    assert_eq!(m.homed(), [false; 3]);
    m.enable().unwrap();
    m.shutdown().unwrap();
    assert_eq!(m.state(), State::Shutdown);
    assert!(sim.device(0).outputs().enabled.iter().all(|e| !e));
    drop(m);
    sim.stop();
}

#[test]
fn corexy_four_z_end_to_end() {
    let cfg = config("corexy-4z-ebb36.kdl");
    let (m, sim) = bring_up(&cfg, &sim_opts([280.0, 270.0, 6.0]));
    let slack = home_all(&m, &sim);
    // Z homed on the toolhead's sensor (relayed), at X150 Y150.
    near(&m, [150.0, 150.0, 3.0]);
    // All four Z motors at the same height.
    let zs: Vec<f64> = m.position().motors[2..6].iter().map(|x| x.mm).collect();
    assert!(zs.iter().all(|z| (z - zs[0]).abs() < 1e-9), "{zs:?}");
    square_and_diagonal(
        &m,
        &sim,
        slack,
        &[
            [100.0, 100.0, 5.0],
            [200.0, 100.0, 5.0],
            [200.0, 200.0, 5.0],
            [100.0, 200.0, 5.0],
            [100.0, 100.0, 5.0],
            [250.0, 30.0, 12.0],
        ],
    );
    m.shutdown().unwrap();
    drop(m);
    sim.stop();
}
