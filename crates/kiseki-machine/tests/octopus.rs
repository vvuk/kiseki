// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! An eight-motor device on the simulator: the Octopus V1.1 H723 board
//! file (8 driver sockets, STEP pins on 4 GPIO ports) as one device of a
//! Trident-like printer (CoreXY, 3 Z, extruder). Test fixture only, not
//! the Trident printer config (bean ksk-ximf). Checks that all 8 sockets
//! come up as motors, that TMC2209 modules in sockets are attached
//! (`kiseki/driver/attach`), configured over their own line and gated, that
//! a socket without a configurable module stays ungated, and that the
//! device's reduced step limit (the H723 multi-port build reports 16 steps
//! per tick) reaches the planner.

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
    run-current 0.8
}
stepper "belt-b" motor="main:MOTOR1" {
    rotation-distance 40
    microsteps 16
    driver "tmc2209" sense-ohm=0.11
    run-current 0.8
}
stepper "z0" motor="main:MOTOR2" {
    rotation-distance 8
    microsteps 16
    driver "tmc2209" sense-ohm=0.11
    run-current 0.8
}
stepper "z1" motor="main:MOTOR3" {
    rotation-distance 8
    microsteps 16
    driver "tmc2209" sense-ohm=0.11
    run-current 0.8
}
stepper "z2" motor="main:MOTOR4" {
    rotation-distance 8
    microsteps 16
    driver "tmc2209" sense-ohm=0.11
    run-current 0.8
}
stepper "extruder" motor="main:MOTOR5" {
    rotation-distance 5.7
    microsteps 16
    driver "plain"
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
        let d = &mut devs[0];
        assert_eq!(d.info.caps.motors, 8, "all 8 sockets are motors");
        assert_eq!(d.info.caps.max_steps_per_tick, 16);
        // Sockets 0..4 hold attached, configured TMC2209 modules; the
        // extruder's `plain` module (socket 5) and the empty sockets 6 and
        // 7 have no bus (ungated, current from VREF).
        for i in 0..5 {
            let info = d.client.driver_info(i).unwrap().unwrap();
            assert!(info.configured && info.address == 0, "socket {i}: {info:?}");
        }
        for i in 5..8 {
            assert_eq!(d.client.driver_info(i).unwrap(), None, "socket {i}");
        }
    });
    // Each module got its run current over its own line (IRUN 25 for
    // 0.8 A with 0.11 R, docs/tmc2209.md) and is enabled.
    {
        let t = sim.device(0).tmc();
        let t = t.lock().unwrap();
        for i in 0..5 {
            let c = &t.chips[i];
            assert_eq!(c.bus, kiseki_sim::socket_bus(i as u8));
            assert_eq!((c.raw(0x10) >> 8) & 0x1F, 25, "socket {i} IRUN");
            assert!(c.enabled);
        }
        assert!(
            t.chips[5].ifcnt() == 0,
            "the plain socket's line never addressed"
        );
    }
    assert!(
        sim.device(0).outputs().enabled[5],
        "plain socket enabled ungated"
    );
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
        e.contains("z0") && e.contains("MOTOR2") && e.contains("unused-motors"),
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
    assert!(
        !out.ever_enabled[2],
        "unused socket's driver enabled at some point"
    );
    assert!(out.enabled[3] && out.enabled[6]);
    let th = sim.toolhead();
    for (got, want) in th.iter().zip([100.0, 120.0, 10.0]) {
        assert!((got - want).abs() < 1e-3, "{th:?}");
    }
    assert_eq!(m.state(), State::Ready);
    drop(m);
    sim.stop();
}

/// A socket the config leaves empty can still be attached by hand (bench
/// use): from then on it is gated; enabling before configuration is
/// refused. Attaching an unused (inert) socket is refused.
#[test]
fn attached_socket_is_gated_until_configured_and_unused_attach_is_refused() {
    let text = TRIDENT_LIKE
        .replace("main:MOTOR5", "main:MOTOR6")
        .replace("main:MOTOR4", "main:MOTOR5")
        .replace("main:MOTOR3", "main:MOTOR4")
        .replace("main:MOTOR2", "main:MOTOR3");
    let cfg = config_text("octopus-gate", &text);
    let mut so = sim_opts([280.0, 280.0, 5.0]);
    so.unused_motors = vec![vec!["MOTOR2".into()]];
    let (m, sim) = bring_up(&cfg, &so);
    m.with_devices(|devs, _| {
        let c = &mut devs[0].client;
        let e = c
            .attach_driver(2, kiseki_proto::DriverKind::Tmc2209, 0)
            .unwrap_err();
        assert!(
            matches!(
                e,
                kiseki_host::HostError::Driver(kiseki_proto::DriverError::Unavailable)
            ),
            "{e:?}"
        );
        // MOTOR7: empty socket, ungated until attached.
        assert_eq!(c.driver_info(7).unwrap(), None);
        c.attach_driver(7, kiseki_proto::DriverKind::Tmc2209, 0)
            .unwrap();
        let e = c.enable_motor(7, true).unwrap_err();
        assert!(
            matches!(e, kiseki_host::HostError::NotConfigured(7)),
            "{e:?}"
        );
        // Configure it like bring-up does; then it enables.
        kiseki_host::tmc2209::setup(c, 7, &kiseki_host::tmc2209::Settings::new(0.11, 0.5)).unwrap();
        assert!(c.enable_motor(7, true).unwrap().enabled);
        c.enable_motor(7, false).unwrap();
    });
    drop(m);
    sim.stop();
}

/// Socket register reads run while the device moves and while a stop
/// group is joined (as during homing): the lines are timed by DMA, not by
/// the CPU with interrupts masked (ksk-exc3). The read in the middle of a
/// blended pair of moves finds motor 0 streaming.
#[test]
fn socket_reads_run_during_motion_and_while_a_group_is_joined() {
    let cfg = config_text("octopus-reads-moving", TRIDENT_LIKE);
    let (m, sim) = bring_up(&cfg, &sim_opts([280.0, 280.0, 5.0]));
    m.with_devices(|devs, _| {
        let c = &mut devs[0].client;
        assert!(c.read_driver_reg(0, 0x06).is_ok());
        let g = kiseki_proto::GroupRef { group: 9, seq: 1 };
        c.request::<kiseki_proto::GroupJoinEp>(&kiseki_proto::GroupJoin {
            group: g,
            motors: 0b1,
            keepalive_ticks: 0,
        })
        .unwrap()
        .unwrap();
        assert!(
            c.read_driver_reg(0, 0x06).is_ok(),
            "read with a group joined"
        );
        c.request::<kiseki_proto::GroupDisarmEp>(&g).unwrap();
    });
    m.home(&[Axis::X, Axis::Y, Axis::Z]).unwrap();
    // A periodic task on the motion thread reads DRV_STATUS of belt-a's
    // socket module every 10 ms, recording whether motor 0 was streaming.
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let s2 = seen.clone();
    m.add_periodic(
        std::time::Duration::from_millis(10),
        Box::new(move |ctx| {
            let c = &mut ctx.devices[0].client;
            let moving = c
                .request::<kiseki_proto::Position>(&kiseki_proto::GetPosition { motor: 0 })
                .map_err(|e| e.to_string())?
                .map_err(|e| format!("{e:?}"))?
                .moving;
            let r = c.read_driver_reg(0, 0x6F).map_err(|e| e.to_string());
            s2.lock().unwrap().push((moving, r));
            Ok(())
        }),
    );
    m.move_to([Some(150.0), Some(150.0), None], 100.0).unwrap();
    let seen = seen.lock().unwrap();
    let during = seen.iter().filter(|(moving, _)| *moving).count();
    assert!(
        during >= 5,
        "reads while motor 0 streamed: {during} of {}",
        seen.len()
    );
    for (moving, r) in seen.iter() {
        assert!(r.is_ok(), "moving {moving}: {r:?}");
    }
    let th = sim.toolhead();
    assert!(
        (th[0] - 150.0).abs() < 1e-3 && (th[1] - 150.0).abs() < 1e-3,
        "{th:?}"
    );
    assert_eq!(m.state(), State::Ready);
    drop(m);
    sim.stop();
}

/// A module that does not answer (no motor power, wrong jumpers, not a
/// TMC2209): bring-up fails with an error naming the socket and what to
/// check.
#[test]
fn a_silent_socket_module_fails_bring_up_with_a_clear_error() {
    let cfg = config_text("octopus-silent", TRIDENT_LIKE);
    let so = sim_opts([280.0, 280.0, 5.0]);
    let (sim, links) = kiseki_machine::sim::SimPrinter::spawn(&cfg, &so).unwrap();
    sim.device(0).tmc().lock().unwrap().chips[3].fault = kiseki_sim::TmcFault::Unpowered;
    let e = match Machine::start(cfg.clone(), links, MachineOptions::default()) {
        Ok(_) => panic!("bring-up accepted a silent module"),
        Err(e) => e.to_string(),
    };
    assert!(
        e.contains("z1")
            && e.contains("socket MOTOR3")
            && e.contains("does not answer")
            && e.contains("motor supply"),
        "{e}"
    );
    sim.stop();
}
