// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! An eight-motor device on the simulator: the Octopus V1.1 H723 board
//! file (8 driver sockets, STEP pins on 4 GPIO ports) as one device of a
//! Trident-like printer (CoreXY, 3 Z, extruder). Test fixture only, not
//! the Trident printer config (bean ksk-ximf). Checks that all 8 sockets
//! come up as motors, that socket motors (no driver register bus) enable
//! and step without a configured gate, and that the device's reduced step
//! limit (the H723 multi-port build reports 17 steps per tick) reaches the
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
    so.max_steps_per_tick = Some(17);
    let (m, sim) = bring_up(&cfg, &so);
    m.with_devices(|devs, _| {
        let d = &devs[0];
        assert_eq!(d.info.caps.motors, 8, "all 8 sockets are motors");
        assert_eq!(d.info.caps.max_steps_per_tick, 17);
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
