// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! TMC2209 configuration and motor enable against the simulator's driver
//! bus (register file behind the real datagram codec), in virtual time.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use kiseki_host::tmc2209::{self, Chopper, MotorBus, Settings, reg};
use kiseki_host::{Client, HostError};
use kiseki_link::vlink::{VirtualLink as MemLink, link_pair};
use kiseki_proto::*;
use kiseki_sim::{SimHandle, SimTmcBus, TmcFault, spawn_virtual};
use std::sync::{Arc, Mutex};

fn setup() -> (Client<MemLink>, SimHandle, Arc<Mutex<SimTmcBus>>) {
    let clock = kiseki_host::World::new(2);
    let (h, d) = link_pair(&clock, 255, 2);
    let sim = spawn_virtual(d, kiseki_sim::SimConfig::default());
    let tmc = sim.tmc();
    let mut c = Client::new(h);
    c.identify().unwrap();
    (c, sim, tmc)
}

fn fault(t: &Arc<Mutex<SimTmcBus>>, motor: usize, f: TmcFault) {
    t.lock().unwrap().chips[motor].fault = f;
}

#[test]
fn info_and_raw_registers() {
    let (mut c, _sim, tmc) = setup();
    assert_eq!(
        c.driver_info(1).unwrap(),
        Some(DriverInfo {
            kind: DriverKind::Tmc2209,
            address: 1,
            configured: false,
        })
    );
    assert!(matches!(
        c.driver_info(9),
        Err(HostError::Driver(DriverError::NoSuchMotor))
    ));
    // IOIN: VERSION 0x21, ENN high (disabled).
    assert_eq!(c.read_driver_reg(0, reg::IOIN).unwrap(), 0x2100_0001);
    assert_eq!(c.read_driver_reg(0, reg::IFCNT).unwrap(), 0);
    let n = tmc2209::write_checked(&mut MotorBus::new(&mut c, 0).unwrap(), reg::GCONF, 0x1C0);
    assert_eq!(n.unwrap(), 1);
    assert_eq!(c.read_driver_reg(0, reg::GCONF).unwrap(), 0x1C0);
    assert_eq!(tmc.lock().unwrap().chips[0].raw(reg::GCONF), 0x1C0);
    // Other chips on the bus did not count it.
    assert_eq!(c.read_driver_reg(1, reg::IFCNT).unwrap(), 0);
    assert!(matches!(
        c.read_driver_reg(0, 0x80),
        Err(HostError::Driver(DriverError::BadRegister))
    ));
}

#[test]
fn apply_configures_and_verifies() {
    let (mut c, _sim, tmc) = setup();
    let s = Settings::new(0.11, 0.8);
    let a = tmc2209::apply(&mut MotorBus::new(&mut c, 2).unwrap(), &s).unwrap();
    assert!(a.was_reset, "fresh chip reports GSTAT.reset");
    assert_eq!(a.ifcnt, 6, "SLAVECONF + 5 writes");
    let t = tmc.lock().unwrap();
    let chip = &t.chips[2];
    assert_eq!(chip.raw(reg::SLAVECONF), 0x200);
    assert_eq!(chip.raw(reg::GCONF), 0x1C0);
    assert_eq!(chip.raw(reg::CHOPCONF), 0x1403_0045);
    assert_eq!(chip.raw(reg::IHOLD_IRUN), 0x0008_190C);
    assert_eq!(chip.raw(reg::GSTAT), 0);
    assert!((a.registers.run_current - 0.7955).abs() < 1e-3);
    drop(t);
    // Applying again: no reset reported now, SpreadCycle.
    let mut s2 = s;
    s2.chopper = Chopper::SpreadCycle;
    let a = tmc2209::apply(&mut MotorBus::new(&mut c, 2).unwrap(), &s2).unwrap();
    assert!(!a.was_reset);
    assert!(!a.status.stealth());
    // apply alone does not mark the motor configured.
    assert!(matches!(
        c.enable_motor(2, true),
        Err(HostError::NotConfigured(2))
    ));
    c.set_driver_configured(2, true).unwrap();
    // Status after enable: CS_ACTUAL follows IRUN in the simulation.
    c.enable_motor(2, true).unwrap();
    let st = tmc2209::status(&mut MotorBus::new(&mut c, 2).unwrap()).unwrap();
    assert_eq!(st.cs_actual(), 25);
    st.check().unwrap();
}

#[test]
fn apply_writes_stallguard_registers() {
    let (mut c, _sim, tmc) = setup();
    let mut s = Settings::new(0.11, 0.8);
    s.stall = Some(tmc2209::Stall {
        sgthrs: 80,
        tcoolthrs: 1172,
    });
    s.tpwmthrs = Some(tmc2209::Tpwmthrs::Zero);
    let a = tmc2209::apply(&mut MotorBus::new(&mut c, 0).unwrap(), &s).unwrap();
    assert_eq!(
        a.ifcnt, 9,
        "SLAVECONF + 5 writes + TPWMTHRS, TCOOLTHRS, SGTHRS"
    );
    let t = tmc.lock().unwrap();
    let chip = &t.chips[0];
    assert_eq!(chip.raw(reg::TPWMTHRS), 0);
    assert_eq!(chip.raw(reg::TCOOLTHRS), 1172);
    assert_eq!(chip.raw(reg::SGTHRS), 80);
    // Without `stall` nothing StallGuard-related is written.
    assert!(t.chips[1].writes.iter().all(|w| w.0 != reg::SGTHRS));
    drop(t);
    // The OTP default back: OTP_TPWMTHRS = 3 (400) read from OTP_READ.
    tmc.lock().unwrap().chips[0].set_otp(3 << 13);
    s.tpwmthrs = Some(tmc2209::Tpwmthrs::OtpDefault);
    tmc2209::apply(&mut MotorBus::new(&mut c, 0).unwrap(), &s).unwrap();
    assert_eq!(tmc.lock().unwrap().chips[0].raw(reg::TPWMTHRS), 400);
}

#[test]
fn otp_tpwmthrs_decodes_the_reset_default() {
    assert_eq!(tmc2209::otp_tpwmthrs(0), 0);
    assert_eq!(tmc2209::otp_tpwmthrs(1 << 13), 200);
    assert_eq!(tmc2209::otp_tpwmthrs(7 << 13), 4000);
    // otp_en_SpreadCycle: OTP 1.x hold SpreadCycle settings, TPWMTHRS 0.
    assert_eq!(tmc2209::otp_tpwmthrs((1 << 23) | (7 << 13)), 0);
}

#[test]
fn tstep_from_speed() {
    // 200 full steps at 1 rev/s: f256 = 51200 Hz, 12 MHz / 51200 = 234.4.
    assert_eq!(tmc2209::tstep(1.0, 200), 234);
    assert_eq!(tmc2209::tstep(-1.0, 200), 234);
    assert_eq!(tmc2209::tstep(0.0, 200), tmc2209::TSTEP_MAX);
    assert_eq!(tmc2209::tstep(1e-9, 200), tmc2209::TSTEP_MAX);
    assert_eq!(tmc2209::tstep(1e9, 200), 1);
}

#[test]
fn apply_reports_bus_faults() {
    let (mut c, _sim, tmc) = setup();
    let s = Settings::new(0.11, 0.8);
    for (f, want) in [
        (TmcFault::Unpowered, DriverError::NoReply),
        (TmcFault::NoReply, DriverError::NoReply),
        (TmcFault::BadCrc, DriverError::BadCrc),
        (TmcFault::WrongAddress, DriverError::BadReply),
        (TmcFault::BadEcho, DriverError::BadEcho),
    ] {
        fault(&tmc, 0, f);
        match tmc2209::apply(&mut MotorBus::new(&mut c, 0).unwrap(), &s) {
            Err(HostError::Driver(e)) => assert_eq!(e, want, "{f:?}"),
            other => panic!("{f:?}: {other:?}"),
        }
    }
    // Lost writes are caught by IFCNT.
    fault(&tmc, 0, TmcFault::DropWrites);
    match tmc2209::apply(&mut MotorBus::new(&mut c, 0).unwrap(), &s) {
        Err(HostError::DriverCheck(m)) => assert!(m.contains("IFCNT"), "{m}"),
        other => panic!("{other:?}"),
    }
    fault(&tmc, 0, TmcFault::None);
    tmc2209::apply(&mut MotorBus::new(&mut c, 0).unwrap(), &s).unwrap();
    // The other chips were never disturbed.
    assert_eq!(tmc.lock().unwrap().chips[1].ifcnt(), 0);
}

#[test]
fn power_cycle_is_seen_as_reset() {
    let (mut c, _sim, tmc) = setup();
    let s = Settings::new(0.11, 0.5);
    tmc2209::apply(&mut MotorBus::new(&mut c, 0).unwrap(), &s).unwrap();
    tmc.lock().unwrap().chips[0].power_cycle();
    let a = tmc2209::apply(&mut MotorBus::new(&mut c, 0).unwrap(), &s).unwrap();
    assert!(a.was_reset);
}

#[test]
fn enable_gates_streams() {
    let (mut c, sim, tmc) = setup();
    let start = |c: &mut Client<MemLink>| {
        let now = c.request::<GetClock>(&()).unwrap().tick;
        c.request::<StartStream>(&StreamStart {
            motor: 0,
            seq: 0,
            start: now.wrapping_add(1_000_000),
            end: true,
            segment: WireSegment {
                duration: 10,
                d1: 0,
                d2: 0,
                d3: 0,
            },
        })
        .unwrap()
    };
    assert_eq!(start(&mut c), Err(EnqueueError::DriverUnconfigured));
    let e = c.enable_motor(0, true).unwrap_err();
    assert!(e.to_string().contains("driver setup 0"), "{e}");
    tmc2209::setup(&mut c, 0, &Settings::new(0.11, 0.5)).unwrap();
    assert_eq!(start(&mut c), Err(EnqueueError::MotorDisabled));
    let ack = c.enable_motor(0, true).unwrap();
    assert!(ack.enabled);
    assert!(sim.outputs().enabled[0]);
    assert!(tmc.lock().unwrap().chips[0].enabled);
    assert_eq!(c.read_driver_reg(0, reg::IOIN).unwrap() & 1, 0, "ENN low");
    let p = c
        .request::<Position>(&GetPosition { motor: 0 })
        .unwrap()
        .unwrap();
    assert!(p.enabled);
    assert!(start(&mut c).is_ok());
    assert!(matches!(
        c.enable_motor(0, false),
        Err(HostError::Enable(EnableError::Busy))
    ));
    c.halt().unwrap();
    assert!(sim.outputs().enabled[0], "halt keeps the driver energised");
    assert!(!c.enable_motor(0, false).unwrap().enabled);
    assert!(!sim.outputs().enabled[0]);
}

#[test]
fn setup_refuses_active_motor_and_device_gates_writes() {
    let (mut c, _sim, tmc) = setup();
    let s = Settings::new(0.11, 0.5);
    // Invalid settings: nothing touches the bus.
    let mut bad = s;
    bad.microsteps = 3;
    assert!(tmc2209::setup(&mut c, 0, &bad).is_err());
    assert_eq!(tmc.lock().unwrap().transactions, 0);
    bad = s;
    bad.hold_fraction = 1.5;
    assert!(tmc2209::setup(&mut c, 0, &bad).is_err());
    assert_eq!(tmc.lock().unwrap().transactions, 0);
    tmc2209::setup(&mut c, 0, &s).unwrap();
    c.enable_motor(0, true).unwrap();
    // Host check.
    match tmc2209::setup(&mut c, 0, &s) {
        Err(HostError::DriverCheck(m)) => assert!(m.contains("enabled"), "{m}"),
        other => panic!("{other:?}"),
    }
    // Device check, bypassing the host library: on the enabled idle motor
    // a retune register is writable (ksk-k5sd), VACTUAL is not.
    c.write_driver_reg(0, reg::GCONF, 0x1C0).unwrap();
    assert!(matches!(
        c.write_driver_reg(0, 0x22, 0),
        Err(HostError::Driver(DriverError::MotorActive))
    ));
    assert!(matches!(
        c.set_driver_configured(0, true),
        Err(HostError::Driver(DriverError::MotorActive))
    ));
    // Reads still work.
    assert_eq!(c.read_driver_reg(0, reg::GCONF).unwrap(), 0x1C0);
    // Done without a write is refused.
    assert!(matches!(
        c.set_driver_configured(1, true),
        Err(HostError::Driver(DriverError::NotWritten))
    ));
}

#[test]
fn driver_reset_unconfigures() {
    let (mut c, _sim, tmc) = setup();
    tmc2209::setup(&mut c, 1, &Settings::new(0.11, 0.5)).unwrap();
    c.enable_motor(1, true).unwrap();
    tmc2209::check_status(&mut c, 1).unwrap();
    tmc.lock().unwrap().chips[1].power_cycle();
    let e = tmc2209::check_status(&mut c, 1).unwrap_err();
    assert!(e.to_string().contains("driver setup 1"), "{e}");
    let p = c
        .request::<Position>(&GetPosition { motor: 1 })
        .unwrap()
        .unwrap();
    assert!(!p.enabled, "released");
    assert!(matches!(
        c.enable_motor(1, true),
        Err(HostError::NotConfigured(1))
    ));
}

/// ksk-k5sd: the current and the chopper change on an enabled motor
/// without a release; the motor stays configured; refused while it moves.
#[test]
fn retune_changes_current_and_chopper_on_an_enabled_motor() {
    let (mut c, sim, tmc) = setup();
    let cfg = Settings {
        chopper: Chopper::SpreadCycle,
        ..Settings::new(0.11, 1.2)
    };
    tmc2209::setup(&mut c, 0, &cfg).unwrap();
    c.enable_motor(0, true).unwrap();
    let homing = Settings {
        chopper: Chopper::StealthChop,
        tpwmthrs: Some(tmc2209::Tpwmthrs::Zero),
        ..Settings::new(0.11, 0.4)
    };
    let r = tmc2209::retune_motor(&mut c, 0, &cfg, &homing).unwrap();
    assert!(r.settle);
    let chip = |t: &Arc<Mutex<SimTmcBus>>, reg: u8| t.lock().unwrap().chips[0].raw(reg);
    let want = tmc2209::registers(&homing, chip(&tmc, reg::CHOPCONF)).unwrap();
    assert_eq!(chip(&tmc, reg::IHOLD_IRUN), want.ihold_irun);
    assert_eq!(chip(&tmc, reg::GCONF), want.gconf);
    assert_eq!(chip(&tmc, reg::TPWMTHRS), 0);
    assert!(sim.outputs().enabled[0]);
    assert_eq!(sim.outputs().releases[0], 0, "never released");
    assert!(c.driver_info(0).unwrap().unwrap().configured);
    // Back, still enabled.
    let restore = Settings {
        tpwmthrs: Some(tmc2209::Tpwmthrs::OtpDefault),
        ..cfg
    };
    let r = tmc2209::retune_motor(&mut c, 0, &homing, &restore).unwrap();
    assert!(!r.settle);
    let want = tmc2209::registers(&cfg, chip(&tmc, reg::CHOPCONF)).unwrap();
    assert_eq!(chip(&tmc, reg::IHOLD_IRUN), want.ihold_irun);
    assert_eq!(chip(&tmc, reg::GCONF), want.gconf);
    assert_eq!(sim.outputs().releases[0], 0);
    // Moving: refused before the bus.
    let now = c.request::<GetClock>(&()).unwrap().tick;
    c.request::<StartStream>(&StreamStart {
        motor: 0,
        seq: 0,
        start: now.wrapping_add(1_000_000),
        end: true,
        segment: WireSegment {
            duration: 10,
            d1: 0,
            d2: 0,
            d3: 0,
        },
    })
    .unwrap()
    .unwrap();
    let e = tmc2209::retune_motor(&mut c, 0, &cfg, &homing).unwrap_err();
    assert!(
        !e.written && e.error.to_string().contains("moving"),
        "{e:?}"
    );
    assert!(matches!(
        c.write_driver_reg(0, reg::IHOLD_IRUN, 0),
        Err(HostError::Driver(DriverError::MotorActive))
    ));
    c.halt().unwrap();
    // A released motor: the writes are a new configuration, marked
    // configured again afterwards.
    c.enable_motor(0, false).unwrap();
    tmc2209::retune_motor(&mut c, 0, &cfg, &homing).unwrap();
    assert!(c.driver_info(0).unwrap().unwrap().configured);
    assert!(c.enable_motor(0, true).unwrap().enabled);
}

/// Review finding 1 (ksk-k5sd): a write lost in the middle of a retune of
/// an enabled motor. `retune` stops at the lost write and `retune_motor`
/// marks the motor unconfigured, so the device releases it: a driver left
/// between two settings never stays energised. Each write of the homing
/// set-up order (current down across a vsense change, into StealthChop)
/// and of the restore order lost in turn.
#[test]
fn retune_with_a_lost_write_releases_the_motor() {
    let cfg = Settings {
        chopper: Chopper::SpreadCycle,
        ..Settings::new(0.11, 1.2)
    };
    let homing = Settings {
        chopper: Chopper::StealthChop,
        tpwmthrs: Some(tmc2209::Tpwmthrs::Zero),
        ..Settings::new(0.11, 0.4)
    };
    let restore = Settings {
        tpwmthrs: Some(tmc2209::Tpwmthrs::OtpDefault),
        ..cfg
    };
    for (from, to, n) in [(cfg, homing, 4), (homing, restore, 4)] {
        for k in 0..n {
            let (mut c, sim, tmc) = setup();
            tmc2209::setup(&mut c, 0, &cfg).unwrap();
            c.enable_motor(0, true).unwrap();
            if from == homing {
                tmc2209::retune_motor(&mut c, 0, &cfg, &homing).unwrap();
            }
            let base = {
                let mut t = tmc.lock().unwrap();
                let b = t.chips[0].writes.len();
                t.chips[0].lose_write_at = Some(b + k);
                b
            };
            let e = tmc2209::retune_motor(&mut c, 0, &from, &to).unwrap_err();
            let s = e.error.to_string();
            assert!(
                e.written && s.contains("lost") && s.contains("marked unconfigured and released"),
                "write {k}: {e:?}"
            );
            assert_eq!(
                tmc.lock().unwrap().chips[0].writes.len(),
                base + k,
                "write {k}: nothing written after the lost one"
            );
            assert!(!sim.outputs().enabled[0], "write {k}: released");
            assert!(!tmc.lock().unwrap().chips[0].enabled);
            assert_eq!(sim.outputs().releases[0], 1, "write {k}");
            assert!(!c.driver_info(0).unwrap().unwrap().configured);
            assert!(c.enable_motor(0, true).is_err(), "gated until set up again");
            tmc2209::setup(&mut c, 0, &cfg).unwrap();
            assert!(c.enable_motor(0, true).unwrap().enabled);
        }
    }
}
