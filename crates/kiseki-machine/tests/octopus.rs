// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! An eight-motor device on the simulator: the Octopus V1.1 H723 board
//! file (8 driver sockets, STEP pins on 4 GPIO ports) as one device of a
//! Trident-like printer (CoreXY, 3 Z, extruder). Test fixture only, not
//! the Trident printer config (bean ksk-ximf). Checks that all 8 sockets
//! come up as motors, that socket motors (no driver register bus) enable
//! and step without a configured gate, and that the device's reduced step
//! limit (the H723 multi-port build reports 16 steps per tick) reaches the
//! planner.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

mod common;
use common::*;
use kiseki_config::Axis;
use kiseki_machine::*;

const TRIDENT_LIKE: &str = r#"
format-version 1
device "main" board="btt-octopus-v1.1-h723" {
    link "usb" id="trident-main"
}
kinematics "corexy" {
    max-velocity 300
    max-accel 3000
    a "belt-a"
    b "belt-b"
    z "z0" "z1" "z2"
    e "extruder"
}
stepper "belt-a" motor="main:MOTOR0" {
    rotation-distance 40
    microsteps 16
    driver "tmc2209" sense-ohm=0.11
}
stepper "belt-b" motor="main:MOTOR1" {
    rotation-distance 40
    microsteps 16
    driver "tmc2209" sense-ohm=0.11
}
stepper "z0" motor="main:MOTOR2" {
    rotation-distance 8
    microsteps 16
    driver "tmc2209" sense-ohm=0.11
}
stepper "z1" motor="main:MOTOR3" {
    rotation-distance 8
    microsteps 16
    driver "tmc2209" sense-ohm=0.11
}
stepper "z2" motor="main:MOTOR4" {
    rotation-distance 8
    microsteps 16
    driver "tmc2209" sense-ohm=0.11
}
stepper "extruder" motor="main:MOTOR5" {
    rotation-distance 5.7
    microsteps 16
    driver "tmc2209" sense-ohm=0.11
}
extruder {
    max-velocity 30
    max-accel 5000
    max-extrude-only-velocity 60
    max-extrude-only-accel 5000
    filament-diameter 1.75
    nozzle-diameter 0.4
}
axis "x" {
    position-min 0
    position-max 300
    endstop "main:DIAG4" trigger="low"
    homing {
        direction "max"
        speed 60
        second-speed 10
        retract 5
    }
}
axis "y" {
    position-min 0
    position-max 300
    endstop "main:DIAG5" trigger="low"
    homing {
        direction "max"
        speed 60
        second-speed 10
        retract 5
    }
}
axis "z" {
    position-min 0
    position-max 250
    max-velocity 15
    max-accel 200
    endstop "main:DIAG6" trigger="low"
    homing {
        direction "min"
        position 0
        speed 8
        second-speed 2
        retract 3
    }
}
"#;

#[test]
fn eight_socket_motors_with_the_multi_port_step_limit() {
    let cfg = config_text("octopus-trident-like", TRIDENT_LIKE);
    let mut so = sim_opts([280.0, 280.0, 5.0]);
    // As the H723 Octopus image reports (kiseki_fw_support::step,
    // 4 STEP ports).
    so.max_steps_per_tick = Some(16);
    let (m, sim) = bring_up(&cfg, &so);
    m.with_devices(|devs, _| {
        let d = &devs[0];
        assert_eq!(d.info.caps.motors, 8, "all 8 sockets are motors");
        assert_eq!(d.info.caps.max_steps_per_tick, 16);
    });
    m.home(&[Axis::X, Axis::Y, Axis::Z]).unwrap();
    let before = sim.motor_steps();
    m.move_to([Some(100.0), Some(120.0), Some(10.0)], 1e4)
        .unwrap();
    let after = sim.motor_steps();
    // belt-a, belt-b and the three Z motors moved.
    for i in 0..5 {
        assert_ne!(
            after[i], before[i],
            "stepper {i} stepped: {before:?} -> {after:?}"
        );
    }
    let th = sim.toolhead();
    for (got, want) in th.iter().zip([100.0, 120.0, 10.0]) {
        assert!((got - want).abs() < 1e-3, "{th:?}");
    }
    assert_eq!(m.state(), State::Ready);
    drop(m);
    sim.stop();
}

/// An image built with `KISEKI_UNUSED_MOTORS=MOTOR2`: motor indices stay
/// the board-file order (MOTOR2 is an inert slot), so a config that names
/// MOTOR2 is refused at bring-up, naming the socket and the build option.
#[test]
fn a_stepper_on_an_unused_socket_is_refused_at_bring_up() {
    let cfg = config_text("octopus-unused-socket", TRIDENT_LIKE);
    let mut so = sim_opts([280.0, 280.0, 5.0]);
    so.unused_motors = vec![vec!["MOTOR2".into()]];
    let (sim, links) = kiseki_machine::sim::SimPrinter::spawn(&cfg, &so).unwrap();
    let e = match Machine::start(cfg.clone(), links, MachineOptions::default()) {
        Ok(_) => panic!("bring-up accepted a stepper on an unused socket"),
        Err(e) => e.to_string(),
    };
    assert!(
        e.contains("z0") && e.contains("MOTOR2") && e.contains("KISEKI_UNUSED_MOTORS"),
        "{e}"
    );
    sim.stop();
}

/// The same image with a config that leaves MOTOR2 out (z0..z2 on
/// MOTOR3..MOTOR5, extruder on MOTOR6): every stepper drives the socket
/// the config names (indices did not close up), MOTOR2 never moves and
/// its driver stays released.
#[test]
fn an_unused_socket_keeps_the_other_motor_indices() {
    let text = TRIDENT_LIKE
        .replace("main:MOTOR5", "main:MOTOR6")
        .replace("main:MOTOR4", "main:MOTOR5")
        .replace("main:MOTOR3", "main:MOTOR4")
        .replace("main:MOTOR2", "main:MOTOR3");
    let cfg = config_text("octopus-unused-kept", &text);
    let mut so = sim_opts([280.0, 280.0, 5.0]);
    so.unused_motors = vec![vec!["MOTOR2".into()]];
    so.max_steps_per_tick = Some(16);
    let (m, sim) = bring_up(&cfg, &so);
    m.with_devices(|devs, _| {
        let caps = devs[0].info.caps;
        assert_eq!(caps.motors, 8);
        assert_eq!(caps.unavailable_motors, 0b0000_0100);
    });
    m.home(&[Axis::X, Axis::Y, Axis::Z]).unwrap();
    // Device outputs by motor index (= board socket order), not by stepper.
    let before = sim.device(0).outputs().steps;
    m.move_to([Some(100.0), Some(120.0), Some(10.0)], 1e4)
        .unwrap();
    let out = sim.device(0).outputs();
    let after = out.steps;
    // The three Z motors on sockets 3, 4 and 5 moved together, upwards.
    let dz = after[3] - before[3];
    assert!(dz > 0, "{before:?} -> {after:?}");
    for i in [4, 5] {
        assert_eq!(
            after[i] - before[i],
            dz,
            "socket {i}: {before:?} -> {after:?}"
        );
    }
    // Belts on 0 and 1 moved; socket 2 never stepped (nor while homing).
    assert!(after[0] != before[0] && after[1] != before[1]);
    assert_eq!(after[2], 0, "unused socket stepped: {after:?}");
    assert!(!out.enabled[2], "unused socket's driver enabled");
    assert!(out.enabled[3] && out.enabled[6]);
    let th = sim.toolhead();
    for (got, want) in th.iter().zip([100.0, 120.0, 10.0]) {
        assert!((got - want).abs() < 1e-3, "{th:?}");
    }
    assert_eq!(m.state(), State::Ready);
    drop(m);
    sim.stop();
}
