// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! TMC5160 drivers on SPI on the simulator, in virtual time (ksk-fu66,
//! ksk-4jik): soldered ones on a bit-banged bus (the Sovol Zero
//! simulation board, configs/sim/sovol-zero-sim-main.board.kdl) and
//! modules in Octopus sockets (their line is the chip select on SPI1).
//! Bring-up configures them through the real fw-core datagram code
//! (`tmc_spi`) and the simulated chip; a driver that does not answer or
//! does not mirror a write leaves its motor unconfigured, released and
//! gated, and bring-up fails.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common;
use common::*;
use kiseki_config::Axis;
use kiseki_machine::*;
use kiseki_sim::SpiFault;

/// Belts as TMC5160 modules (0.075 Ohm, 1.5 A), Z as TMC2209 modules.
fn octopus() -> String {
    let base = r#"
format-version 1
device "main" board="btt-octopus-v1.1-h723" {
    link "usb" id="spi-main"
}
spi-bus "drivers" from="main:SPI1-BUS"
kinematics "corexy" {
    max-velocity 300
    max-accel 3000
    a "belt-a"
    b "belt-b"
    z "z0"
}
stepper "belt-a" motor="main:MOTOR0" {
    rotation-distance 40
    microsteps 16
    driver "tmc5160" sense-ohm=0.075 bus="drivers"
    run-current 1.5
}
stepper "belt-b" motor="main:MOTOR1" {
    rotation-distance 40
    microsteps 16
    driver "tmc5160" sense-ohm=0.075 bus="drivers"
    run-current 1.5
    driver-mode "spreadcycle"
}
stepper "z0" motor="main:MOTOR2" {
    rotation-distance 8
    microsteps 16
    driver "tmc2209" sense-ohm=0.11
    run-current 0.8
}
axis "x" {
    position-min 0
    position-max 300
    endstop "main:DIAG4" trigger="low"
    homing { direction "max"; speed 60; second-speed 10; retract 5; }
}
axis "y" {
    position-min 0
    position-max 300
    endstop "main:DIAG5" trigger="low"
    homing { direction "max"; speed 60; second-speed 10; retract 5; }
}
axis "z" {
    position-min 0
    position-max 250
    max-velocity 15
    max-accel 200
    endstop "main:DIAG6" trigger="low"
    homing { direction "min"; position 0; speed 8; second-speed 2; retract 3; }
}
"#;
    base.to_string()
}

/// The TMC5160 modules (the image's table: `Spi` entries, the socket's
/// line their chip select) and the TMC2209 module are configured by
/// bring-up and move.
#[test]
fn socket_modules_are_configured_and_move() {
    let cfg = config_text("tmc5160-octopus", &octopus());
    let (m, sim) = bring_up(&cfg, &sim_opts([280.0, 280.0, 5.0]));
    m.with_devices(|devs, _| {
        let d = &mut devs[0];
        for i in 0..2 {
            let info = d.client.driver_info(i).unwrap().unwrap();
            assert_eq!(info.kind, kiseki_proto::DriverKind::Tmc5160);
            assert!(info.configured, "{info:?}");
        }
        let z = d.client.driver_info(2).unwrap().unwrap();
        assert_eq!(z.kind, kiseki_proto::DriverKind::Tmc2209);
    });
    {
        let t = sim.device(0).tmc();
        let t = t.lock().unwrap();
        for i in 0..2 {
            let c = t.spi[i].as_ref().unwrap();
            // 1.5 A on 0.075 Ohm: IRUN 31, GLOBALSCALER 125
            // (docs/tmc5160.md "Current").
            assert_eq!((c.raw(0x10) >> 8) & 0x1F, 31, "IRUN {i}");
            assert_eq!(c.raw(0x0B), 125, "GLOBALSCALER {i}");
            // MRES 16 microsteps = 4, TOFF 3.
            assert_eq!((c.raw(0x6C) >> 24) & 0xF, 4);
            assert_eq!(c.raw(0x6C) & 0xF, 3);
            assert!(c.enabled && c.cs_actual() == 31);
            // GSTAT cleared.
            assert_eq!(c.raw(0x01), 0);
        }
        // StealthChop on belt-a (the default), SpreadCycle on belt-b.
        assert_ne!(t.spi[0].as_ref().unwrap().raw(0x00) & 4, 0);
        assert_eq!(t.spi[1].as_ref().unwrap().raw(0x00) & 4, 0);
        // The TMC2209 socket keeps its UART line.
        assert_eq!((t.chips[2].raw(0x10) >> 8) & 0x1F, 25);
    }
    m.home(&[Axis::X, Axis::Y, Axis::Z]).unwrap();
    let before = sim.motor_steps();
    m.move_to([Some(100.0), Some(120.0), Some(10.0)], 1e4)
        .unwrap();
    let after = sim.motor_steps();
    for i in 0..3 {
        assert_ne!(after[i], before[i], "{before:?} -> {after:?}");
    }
    drop(m);
    sim.stop();
}

/// Bring `cfg` up on the simulator with `fault` on the SPI chip of
/// `motor` of device 0: bring-up must fail naming `stepper`, and no motor
/// may be energised. Then a fresh host session asks the device to enable
/// that motor: refused (`NotConfigured`), which only the device's gate
/// stands behind (the failed host is gone), and the chip stays released.
fn failed_setup_is_gated(
    cfg: &kiseki_config::PrinterConfig,
    motor: u8,
    stepper: &str,
    fault: SpiFault,
) {
    use kiseki_machine::sim::Reattach;
    let (sim, links) =
        kiseki_machine::sim::SimPrinter::spawn(cfg, &sim_opts([100.0, 100.0, 5.0])).unwrap();
    let mut ports: Vec<Reattach> = links
        .into_iter()
        .map(|l| Reattach::new(l).expect("a virtual link"))
        .collect();
    sim.device(0).tmc().lock().unwrap().spi[usize::from(motor)]
        .as_mut()
        .unwrap()
        .fault = fault;
    let links = ports.iter_mut().map(Reattach::link).collect();
    let e = match Machine::start(cfg.clone(), links, MachineOptions::default()) {
        Ok(_) => panic!("{fault:?}: bring-up accepted a failed TMC5160"),
        Err(e) => e.to_string(),
    };
    assert!(e.contains(stepper), "{fault:?}: {e}");
    // K-604: no TMC2209 advice (UART jumpers, MS1/MS2) for a TMC5160.
    assert!(!e.contains("TMC2209"), "{fault:?}: {e}");
    let energised =
        |sim: &kiseki_machine::sim::SimPrinter| sim.device(0).outputs().enabled.iter().any(|e| *e);
    assert!(!energised(&sim), "{fault:?}: a motor was energised");
    // A new session asks for the motor directly.
    let MachineLink::Virtual(l) = ports[0].link() else {
        unreachable!()
    };
    let mut c = kiseki_host::Client::new(l);
    c.identify().unwrap();
    let info = c.driver_info(motor).unwrap().unwrap();
    assert_eq!(info.kind, kiseki_proto::DriverKind::Tmc5160, "{fault:?}");
    assert!(!info.configured, "{fault:?}: marked configured");
    let r = c.enable_motor(motor, true);
    assert!(
        matches!(r, Err(kiseki_host::HostError::NotConfigured(m)) if m == motor),
        "{fault:?}: enable after a failed setup: {r:?}"
    );
    assert!(!energised(&sim), "{fault:?}: a motor was energised");
    assert!(
        !sim.device(0).tmc().lock().unwrap().spi[usize::from(motor)]
            .as_ref()
            .unwrap()
            .enabled
    );
    drop(c);
    sim.stop();
}

/// Every fault, on the Octopus (a module in a socket on hardware SPI1):
/// absent (MISO high), MISO held low, writes corrupted on the wire, only
/// the write-only current registers corrupted (nothing but the device's
/// mirror check sees that), a driver error. Bring-up fails naming the
/// stepper, the motor is not configured, and the device refuses to enable
/// it afterwards.
#[test]
fn a_failed_tmc5160_setup_leaves_the_motor_released_and_gated() {
    let cfg = config_text("tmc5160-octopus-fault", &octopus());
    for fault in FAULTS {
        failed_setup_is_gated(&cfg, 1, "belt-b", fault);
    }
}

/// The same on the Sovol Zero simulation (a soldered TMC5160 on a
/// bit-banged bus): the board driver is gated from boot.
#[test]
fn a_failed_soldered_tmc5160_setup_leaves_the_motor_released_and_gated() {
    let cfg = config("sovol-zero-sim.kdl");
    for fault in FAULTS {
        failed_setup_is_gated(&cfg, 0, "belt-a", fault);
    }
}

/// A failed re-setup after host loss leaves the motor gated (review
/// finding 1 of driver table slice 3): session 1 configures the Sovol
/// Zero's soldered TMC5160s, the host is lost (the device releases the
/// motors and keeps their flags), the chip on motor 0 then goes silent
/// (motor supply cycled). Session 2's bring-up fails on it, and a raw
/// enable must be refused: setup marks the motor unconfigured before its
/// first register access, which for the TMC5160 is a read that would
/// otherwise leave session 1's flag standing.
#[test]
fn a_failed_resetup_after_host_loss_leaves_the_motor_gated() {
    use kiseki_machine::sim::Reattach;
    let cfg = config("sovol-zero-sim.kdl");
    let (sim, links) =
        kiseki_machine::sim::SimPrinter::spawn(&cfg, &sim_opts([100.0, 100.0, 5.0])).unwrap();
    let mut ports: Vec<Reattach> = links
        .into_iter()
        .map(|l| Reattach::new(l).expect("a virtual link"))
        .collect();
    let links = ports.iter_mut().map(Reattach::link).collect();
    let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    for p in &ports {
        p.sever();
    }
    let clk = sim.clock().clone();
    let _ = clk.spawn_daemon("dead-host-drop", move || drop(m));
    clk.sleep(std::time::Duration::from_secs(7));
    assert!(
        sim.device(0).outputs().enabled.iter().all(|e| !e),
        "host loss released the motors"
    );
    sim.device(0).tmc().lock().unwrap().spi[0]
        .as_mut()
        .unwrap()
        .fault = SpiFault::Absent;
    let links = ports.iter_mut().map(Reattach::link).collect();
    let e = match Machine::start(cfg.clone(), links, MachineOptions::default()) {
        Ok(_) => panic!("bring-up accepted a silent TMC5160"),
        Err(e) => e.to_string(),
    };
    assert!(e.contains("belt-a"), "{e}");
    assert!(!e.contains("TMC2209"), "{e}");
    let MachineLink::Virtual(l) = ports[0].link() else {
        unreachable!()
    };
    let mut c = kiseki_host::Client::new(l);
    c.identify().unwrap();
    let info = c.driver_info(0).unwrap().unwrap();
    assert!(!info.configured, "stale configured flag: {info:?}");
    let r = c.enable_motor(0, true);
    assert!(
        matches!(r, Err(kiseki_host::HostError::NotConfigured(0))),
        "enable after a failed re-setup: {r:?}"
    );
    assert!(
        sim.device(0).outputs().enabled.iter().all(|e| !e),
        "a motor was energised"
    );
    drop(c);
    sim.stop();
}

const FAULTS: [SpiFault; 5] = [
    SpiFault::Absent,
    SpiFault::MisoLow,
    SpiFault::CorruptWrites,
    SpiFault::CorruptWriteOnly,
    SpiFault::DriverError,
];

/// The Sovol Zero simulation's Z (ksk-on50): a soldered TMC2209 on its own
/// single-wire line (`comm-pin "PD8" address=3`, 0.150 Ohm), in the
/// image's table with the board's address and configured over the line
/// beside the soldered SPI drivers.
#[test]
fn a_soldered_tmc2209_on_its_own_line_comes_up_configured() {
    let cfg = config("sovol-zero-sim.kdl");
    let z = &cfg.steppers[2];
    let d = z.driver.as_ref().unwrap();
    assert_eq!(
        (d.address, d.sense_ohm, d.socket.as_deref()),
        (3, 0.150, Some("Z"))
    );
    assert!(
        z.module.is_none(),
        "a board fact, not a printer-config module"
    );
    let (m, sim) = bring_up(&cfg, &sim_opts([100.0, 100.0, 5.0]));
    m.with_devices(|devs, _| {
        let info = devs[0].client.driver_info(2).unwrap().unwrap();
        assert_eq!(info.kind, kiseki_proto::DriverKind::Tmc2209);
        assert_eq!(info.address, 3);
        assert!(info.configured);
    });
    {
        let t = sim.device(0).tmc();
        let t = t.lock().unwrap();
        let c = &t.chips[2];
        assert_eq!((c.bus, c.address), (kiseki_sim::socket_bus(2), 3));
        // The run current (0.8 A) with the board's 0.150 Ohm (docs/tmc2209.md
        // current rule): vsense 1 tops out at 32/32 x 0.18 / 0.17 / sqrt 2 =
        // 0.75 A, so vsense 0 and IRUN 17: 18/32 x 0.325 / 0.17 / sqrt 2 =
        // 0.76 A.
        assert_eq!((c.raw(0x10) >> 8) & 0x1F, 17, "IRUN");
        assert_eq!(c.raw(0x6C) & (1 << 17), 0, "vsense 0");
        assert!(c.enabled);
    }
    m.home(&[Axis::Z]).unwrap();
    drop(m);
    sim.stop();
}

/// Before any setup, a fresh host session cannot enable a driver the
/// image's table holds (driver table slice 3, user decision 2026-12-08;
/// the regression test for ksk-pukh, where the Sovol Z line was ungated
/// until an attach): the Sovol Zero's Z on its own line and its soldered
/// TMC5160s, and the Octopus's TMC5160 and TMC2209 socket modules. The
/// enable is refused `NotConfigured` and no ENABLE pin moves.
#[test]
fn every_table_driver_is_gated_before_setup() {
    for (cfg, motors) in [
        (config("sovol-zero-sim.kdl"), [0u8, 1, 2]),
        (config_text("tmc5160-octopus-gated", &octopus()), [0, 1, 2]),
    ] {
        let (sim, links) =
            kiseki_machine::sim::SimPrinter::spawn(&cfg, &sim_opts([100.0, 100.0, 5.0])).unwrap();
        let mut ports: Vec<kiseki_machine::sim::Reattach> = links
            .into_iter()
            .map(|l| kiseki_machine::sim::Reattach::new(l).expect("a virtual link"))
            .collect();
        let MachineLink::Virtual(l) = ports[0].link() else {
            unreachable!()
        };
        let mut c = kiseki_host::Client::new(l);
        c.identify().unwrap();
        for m in motors {
            let info = c.driver_info(m).unwrap().unwrap();
            assert!(!info.configured, "motor {m}: {info:?}");
            let r = c.enable_motor(m, true);
            assert!(
                matches!(r, Err(kiseki_host::HostError::NotConfigured(n)) if n == m),
                "motor {m}: {r:?}"
            );
        }
        // The Sovol Z: the board's TMC2209 at address 3 on its line.
        if cfg.steppers[2].module.is_none() {
            let z = c.driver_info(2).unwrap().unwrap();
            assert_eq!((z.kind, z.address), (kiseki_proto::DriverKind::Tmc2209, 3));
        }
        assert!(
            sim.device(0).outputs().ever_enabled.iter().all(|e| !e),
            "a driver was energised before its setup"
        );
        drop(c);
        sim.stop();
    }
}

/// A soldered line driver that does not answer (no motor supply): the
/// error says what to check, and the motor is never energised.
#[test]
fn a_silent_soldered_line_driver_says_what_to_check() {
    let cfg = config("sovol-zero-sim.kdl");
    let so = sim_opts([100.0, 100.0, 5.0]);
    let (sim, links) = kiseki_machine::sim::SimPrinter::spawn(&cfg, &so).unwrap();
    sim.device(0).tmc().lock().unwrap().chips[2].fault = kiseki_sim::TmcFault::Unpowered;
    let Err(e) = Machine::start(cfg.clone(), links, MachineOptions::default()) else {
        panic!("accepted");
    };
    let e = e.to_string();
    for want in [
        "stepper `stepper-z`",
        "soldered TMC2209 on stepper Z's line",
        "address 3",
        "motor supply",
        "board file's address",
    ] {
        assert!(e.contains(want), "{want:?} missing: {e}");
    }
    assert!(!sim.device(0).outputs().ever_enabled[2]);
    sim.stop();
}

/// The Sovol Zero simulation: X/Y soldered TMC5160s on a bit-banged SPI
/// bus with their own chip selects, Z on a TMC2209 on its own line.
#[test]
fn soldered_tmc5160s_on_a_gpio_bus() {
    let cfg = config("sovol-zero-sim.kdl");
    let (m, sim) = bring_up(&cfg, &sim_opts([100.0, 100.0, 5.0]));
    m.with_devices(|devs, _| {
        for i in 0..2 {
            let info = devs[0].client.driver_info(i).unwrap().unwrap();
            assert_eq!(info.kind, kiseki_proto::DriverKind::Tmc5160);
            assert!(info.configured);
        }
    });
    {
        let t = sim.device(0).tmc();
        let t = t.lock().unwrap();
        for i in 0..2 {
            let c = t.spi[i].as_ref().unwrap();
            // Whatever the config's run current, it decodes to at most it.
            let gs = match c.raw(0x0B) {
                0 => 256,
                g => g,
            };
            let irun = (c.raw(0x10) >> 8) & 0x1F;
            let amps = f64::from(gs) / 256.0 * f64::from(irun + 1) / 32.0 * 0.325
                / 0.075
                / std::f64::consts::SQRT_2;
            let want = cfg.steppers[i].driver.as_ref().unwrap().run_current;
            assert!(amps <= want && amps > want * 0.98, "{amps} vs {want}");
            assert!(c.enabled);
        }
    }
    drop(m);
    sim.stop();
}
