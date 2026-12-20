// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! An eight-motor device on the simulator: the Octopus V1.1 H723 board
//! file (8 driver sockets, STEP pins on 4 GPIO ports) as one device of a
//! Trident-like printer (CoreXY, 3 Z, extruder). Test fixture only, not
//! the Trident printer config (bean ksk-ximf). Checks that all 8 sockets
//! come up as motors, that the TMC2209 modules the config names are in the
//! image's driver table (`socket-modules`), gated from boot and configured
//! over their own line, that a socket whose module the config calls
//! `plain` stays ungated and is never addressed, that sockets no stepper
//! uses are inert, and that the device's reduced step limit (the H723
//! multi-port build reports 16 steps per tick) reaches the planner.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common;
use common::*;
use kiseki_config::Axis;
use kiseki_machine::sim::{Reattach, SimPrinter};
use kiseki_machine::*;
use kiseki_proto::{DriverError, GroupError, GroupJoin, GroupJoinEp, GroupRef};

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
heater "hotend" output="main:HE0" sensor="main:T0" {
    sensor-type "ntc-100k-3950"
    max-temp 280
    max-target 270
}
toolhead "t0" {
    heater "hotend"
    extruder {
        stepper "extruder"
        max-velocity 30
        max-accel 5000
        max-extrude-only-velocity 60
        max-extrude-only-accel 5000
        filament-diameter 1.75
        nozzle-diameter 0.4
    }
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

/// `SET_TMC_FIELD` on a `plain` module (no register interface): refused,
/// naming the stepper; a TMC2209 socket module beside it takes it.
#[test]
fn set_tmc_field_refuses_a_plain_module() {
    let cfg = config_text("octopus-tmc-field-plain", TRIDENT_LIKE);
    let (m, sim) = bring_up(&cfg, &sim_opts([280.0, 280.0, 5.0]));
    let e = m.set_tmc_field("extruder", TmcField::Toff, 0).unwrap_err();
    assert!(matches!(e, MachineError::Refused(_)), "{e:?}");
    assert!(
        e.to_string()
            .contains("stepper `extruder` has no TMC2209 or TMC5160"),
        "{e}"
    );
    assert_eq!(m.state(), State::Ready);
    let r = m.set_tmc_field("z1", TmcField::Toff, 0).unwrap();
    assert_eq!((r.previous, r.drives.as_slice()), (5, &[Axis::Z][..]));
    m.shutdown().unwrap();
    drop(m);
    sim.stop();
}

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
        // Sockets 0..4 hold configured TMC2209 modules (the image's
        // table); the extruder's `plain` module (socket 5) has no bus
        // (ungated, current from VREF); sockets 6 and 7, used by no
        // stepper, are inert.
        for i in 0..5 {
            let info = d.client.driver_info(i).unwrap().unwrap();
            assert!(info.configured && info.address == 0, "socket {i}: {info:?}");
        }
        assert_eq!(d.client.driver_info(5).unwrap(), None, "socket 5");
        assert_eq!(d.info.caps.unavailable_motors, 0b1100_0000);
        for i in 6..8 {
            assert!(
                matches!(
                    d.client.driver_info(i),
                    Err(kiseki_host::HostError::Driver(DriverError::Unavailable))
                ),
                "socket {i}"
            );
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

/// An image built with `unused-motors "MOTOR2"`: motor indices stay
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
        // MOTOR2 by the image's `unused-motors`, MOTOR7 used by no stepper.
        assert_eq!(caps.unavailable_motors, 0b1000_0100);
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

/// What a fresh host session sees on device 0 before any bring-up has
/// configured the socket modules: every socket motor the image's table
/// holds (`gated`) refuses enable and group join (`NotConfigured`); the
/// `plain` socket (MOTOR5) enables at once (no register bus). No attach
/// exists, so there is no ungated window.
fn assert_gated(port: &mut Reattach, gated: &[u8]) {
    let MachineLink::Virtual(l) = port.link() else {
        unreachable!("a virtual link")
    };
    let mut c = kiseki_host::Client::new(l);
    c.identify().unwrap();
    for &m in gated {
        let info = c.driver_info(m).unwrap().unwrap();
        assert!(!info.configured, "motor {m}: {info:?}");
        let e = c.enable_motor(m, true).unwrap_err();
        assert!(
            matches!(e, kiseki_host::HostError::NotConfigured(n) if n == m),
            "motor {m}: {e:?}"
        );
        let j = c
            .request::<GroupJoinEp>(&GroupJoin {
                group: GroupRef { group: 7, seq: 1 },
                motors: 1 << m,
                keepalive_ticks: 0,
            })
            .unwrap();
        assert_eq!(j, Err(GroupError::NotConfigured), "motor {m}");
    }
    assert!(c.enable_motor(5, true).unwrap().enabled, "plain socket");
    c.enable_motor(5, false).unwrap();
}

/// The socket modules are gated from boot (driver table slice 3; was
/// ksk-pukh's concern): before any setup a fresh session cannot enable
/// them; a module that does not answer fails bring-up and its motor stays
/// gated; after the host is lost the device releases every driver and
/// keeps the configured flags (RAM), and a new host's bring-up sets every
/// module up again.
#[test]
fn socket_modules_are_gated_from_boot_and_after_a_failed_setup() {
    let cfg = config_text("octopus-gated-from-boot", TRIDENT_LIKE);
    let (sim, links) = SimPrinter::spawn(&cfg, &sim_opts([280.0, 280.0, 5.0])).unwrap();
    let mut ports: Vec<Reattach> = links
        .into_iter()
        .map(|l| Reattach::new(l).expect("a virtual link"))
        .collect();
    assert_gated(&mut ports[0], &[0, 1, 2, 3, 4]);
    assert!(
        sim.device(0).outputs().ever_enabled[..5].iter().all(|e| !e),
        "a socket motor was energised before its setup"
    );
    // MOTOR3's module does not answer: bring-up fails, MOTOR3 stays gated.
    sim.device(0).tmc().lock().unwrap().chips[3].fault = kiseki_sim::TmcFault::Unpowered;
    let links: Vec<MachineLink> = ports.iter_mut().map(Reattach::link).collect();
    let e = match Machine::start(cfg.clone(), links, MachineOptions::default()) {
        Ok(_) => panic!("bring-up accepted a silent module"),
        Err(e) => e.to_string(),
    };
    assert!(e.contains("socket MOTOR3"), "{e}");
    assert_gated(&mut ports[0], &[3]);
    assert!(
        !sim.device(0).outputs().ever_enabled[3],
        "MOTOR3 energised after its failed setup"
    );
    // Fitted again: bring-up passes and enables; then the host dies.
    sim.device(0).tmc().lock().unwrap().chips[3].fault = kiseki_sim::TmcFault::None;
    let links: Vec<MachineLink> = ports.iter_mut().map(Reattach::link).collect();
    let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    assert!(sim.device(0).outputs().enabled[..5].iter().all(|e| *e));
    for p in &ports {
        p.sever();
    }
    let clk = sim.clock().clone();
    let _ = clk.spawn_daemon("dead-host-drop", move || drop(m));
    // The device's host-loss timeout (default 5 s) releases every driver;
    // the configured flags stay.
    clk.sleep(std::time::Duration::from_secs(7));
    assert!(sim.device(0).outputs().enabled.iter().all(|e| !e));
    {
        let MachineLink::Virtual(l) = ports[0].link() else {
            unreachable!()
        };
        let mut c = kiseki_host::Client::new(l);
        c.identify().unwrap();
        for i in 0..5 {
            assert!(c.driver_info(i).unwrap().unwrap().configured, "motor {i}");
        }
    }
    // A new host sets every module up again and runs.
    let links: Vec<MachineLink> = ports.iter_mut().map(Reattach::link).collect();
    let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    assert_eq!(m.state(), State::Ready);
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
