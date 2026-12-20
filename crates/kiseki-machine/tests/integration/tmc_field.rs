// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `SET_TMC_FIELD` TOFF ([`Machine::set_tmc_field`]) on the simulator, in
//! virtual time: the Sovol Zero simulation (CoreXY, soldered TMC5160s on
//! X/Y over SPI, a TMC2209 on Z on its own line), the Ender 3 fixture
//! (Cartesian, TMC2209s on the SKR's UART) and the Trident (sensorless
//! homing, which rewrites CHOPCONF for its switch and restore). TOFF 0
//! keeps the motor enabled and its axes homed, moves still run; TOFF back
//! to non-zero unhomes the axes the stepper drives; every other CHOPCONF
//! field stays; the value survives a release and enable, a homing switch
//! and a recover; a driver reset is still caught; a failure after the
//! write faults, and bring-up drops the value; the settle wait (and a
//! halt ending it); the extruder and one of several Z motors; the
//! refusals by machine state.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common;
use common::*;
use kiseki_config::Axis;
use kiseki_machine::sim::SimPrinter;
use kiseki_machine::*;

const CHOPCONF: u8 = 0x6C;

/// CHOPCONF of the Sovol simulation's TMC5160 on `motor` (0, 1).
fn spi_chopconf(sim: &SimPrinter, motor: usize) -> u32 {
    sim.device(0).tmc().lock().unwrap().spi[motor]
        .as_ref()
        .unwrap()
        .raw(CHOPCONF)
}

/// CHOPCONF of the TMC2209 on `motor` of device 0.
fn uart_chopconf(sim: &SimPrinter, motor: usize) -> u32 {
    sim.device(0).tmc().lock().unwrap().chips[motor].raw(CHOPCONF)
}

fn toff(m: &Machine, stepper: &str, v: u32) -> TmcFieldSet {
    m.set_tmc_field(stepper, TmcField::Toff, v).unwrap()
}

/// The Sovol Zero use: home, both belt drivers' bridges off, a move runs
/// (its steps generated, the motors still enabled, nothing faults, the
/// axes stay homed); TOFF back on one belt unhomes X and Y (both enter a
/// CoreXY belt's position), not Z; re-homing works.
#[test]
fn sovol_belts_off_keep_homing_and_moves_run_restore_unhomes_x_and_y() {
    let cfg = config("sovol-zero-sim.kdl");
    let (m, sim) = bring_up(&cfg, &sim_opts([75.0, 75.0, 20.0]));
    m.home(&[Axis::X, Axis::Y, Axis::Z]).unwrap();
    let before = [spi_chopconf(&sim, 0), spi_chopconf(&sim, 1)];
    assert_eq!(before.map(|c| c & 0xF), [3, 3]);
    for (i, s) in ["belt-a", "belt-b"].into_iter().enumerate() {
        let r = toff(&m, s, 0);
        assert_eq!((r.value, r.previous), (0, 3));
        assert!(r.unpowered());
        assert_eq!(r.drives, [Axis::X, Axis::Y]);
        assert!(r.unhomed.is_empty());
        // TOFF 0, every other field as bring-up wrote it.
        assert_eq!(spi_chopconf(&sim, i), before[i] & !0xF);
    }
    assert_eq!(m.homed(), [true; 3]);
    assert_eq!(m.state(), State::Ready);
    assert!(sim.device(0).outputs().enabled[0] && sim.device(0).outputs().enabled[1]);
    m.with_devices(|devs, _| {
        for i in 0..2 {
            assert!(devs[0].client.driver_info(i).unwrap().unwrap().configured);
            // The driver's status reads clean: TOFF 0 is not a reset.
            kiseki_host::tmc5160::check_status(&mut devs[0].client, i).unwrap();
        }
    });
    let steps = sim.motor_steps();
    m.move_to([Some(20.0), Some(30.0), None], 300.0).unwrap();
    m.wait_idle().unwrap();
    let after = sim.motor_steps();
    assert!(
        after[0] != steps[0] && after[1] != steps[1],
        "{steps:?} -> {after:?}"
    );
    // A few seconds of the service loop: nothing faults.
    m.clock().sleep(std::time::Duration::from_secs(3));
    assert_eq!(m.state(), State::Ready);
    assert_eq!(m.homed(), [true; 3]);
    // Powered again: X and Y unhomed, Z kept.
    let r = toff(&m, "belt-a", 3);
    assert_eq!((r.value, r.previous), (3, 0));
    assert_eq!(r.unhomed, [Axis::X, Axis::Y]);
    assert_eq!(m.homed(), [false, false, true]);
    assert_eq!(spi_chopconf(&sim, 0), before[0]);
    // The second belt: nothing left to unhome.
    let r = toff(&m, "belt-b", 3);
    assert!(r.unhomed.is_empty());
    assert_eq!(spi_chopconf(&sim, 1), before[1]);
    m.home(&[Axis::X, Axis::Y]).unwrap();
    assert_eq!(m.homed(), [true; 3]);
    m.shutdown().unwrap();
    drop(m);
    sim.stop();
}

/// The Sovol's Z, a TMC2209 on its own line: TOFF 0 and back, Z alone
/// unhomed; a value other than 0 to another non-zero one unhomes nothing.
#[test]
fn sovol_z_tmc2209_toff() {
    let cfg = config("sovol-zero-sim.kdl");
    let (m, sim) = bring_up(&cfg, &sim_opts([75.0, 75.0, 20.0]));
    m.home(&[Axis::X, Axis::Y, Axis::Z]).unwrap();
    let before = uart_chopconf(&sim, 2);
    assert_eq!(before & 0xF, 5);
    let r = toff(&m, "stepper-z", 0);
    assert_eq!((r.previous, r.drives.as_slice()), (5, &[Axis::Z][..]));
    assert_eq!(uart_chopconf(&sim, 2), before & !0xF);
    m.move_to([None, None, Some(25.0)], 10.0).unwrap();
    assert_eq!(m.homed(), [true; 3]);
    let r = toff(&m, "stepper-z", 4);
    assert_eq!(r.unhomed, [Axis::Z]);
    assert_eq!(m.homed(), [true, true, false]);
    assert_eq!(uart_chopconf(&sim, 2), (before & !0xF) | 4);
    let r = toff(&m, "stepper-z", 5);
    assert!(r.unhomed.is_empty());
    assert_eq!(uart_chopconf(&sim, 2), before);
    m.shutdown().unwrap();
    drop(m);
    sim.stop();
}

/// Cartesian: the X stepper's TOFF back unhomes X only.
#[test]
fn cartesian_restore_unhomes_only_the_steppers_axis() {
    let cfg = config("ender3-skr-mini-test-fixture.kdl");
    let (m, sim) = bring_up(&cfg, &sim_opts([100.0, 100.0, 10.0]));
    m.home(&[Axis::X, Axis::Y]).unwrap();
    let before = uart_chopconf(&sim, 0);
    let r = toff(&m, "stepper-x", 0);
    assert_eq!(r.drives, [Axis::X]);
    assert_eq!(uart_chopconf(&sim, 0), before & !0xF);
    m.move_to([Some(50.0), Some(60.0), None], 100.0).unwrap();
    assert_eq!(&m.homed()[..2], [true, true]);
    let r = toff(&m, "stepper-x", 5);
    assert_eq!(r.unhomed, [Axis::X]);
    assert_eq!(&m.homed()[..2], [false, true]);
    assert_eq!(uart_chopconf(&sim, 0), before);
    m.shutdown().unwrap();
    drop(m);
    sim.stop();
}

/// The value stays through a release and enable (the device keeps the
/// driver's registers), and in Configured it can be set too; a recover
/// keeps it and says so; refusals change nothing.
#[test]
fn toff_survives_release_enable_and_recover_refusals_change_nothing() {
    let cfg = config("sovol-zero-sim.kdl");
    let (m, sim) = bring_up(&cfg, &sim_opts([75.0, 75.0, 20.0]));
    toff(&m, "belt-a", 0);
    m.disable().unwrap();
    assert_eq!(m.state(), State::Configured);
    // Released: set (and kept configured: the device would gate it).
    toff(&m, "belt-b", 0);
    m.enable().unwrap();
    assert_eq!(m.state(), State::Ready);
    assert_eq!(spi_chopconf(&sim, 0) & 0xF, 0);
    assert_eq!(spi_chopconf(&sim, 1) & 0xF, 0);
    m.home(&[Axis::X, Axis::Y]).unwrap();
    // A fault and recover: no driver register is written; the warning
    // names both steppers.
    m.halt("test");
    assert!(matches!(m.state(), State::Faulted(_)));
    assert_eq!(m.recover().unwrap(), State::Ready);
    let w = m.take_warnings().join("\n");
    assert!(
        w.contains("belt-a") && w.contains("belt-b") && w.contains("unpowered"),
        "{w}"
    );
    assert_eq!(spi_chopconf(&sim, 0) & 0xF, 0);
    // Refusals.
    let chop = spi_chopconf(&sim, 0);
    for (s, v, says) in [
        ("belt-q", 3, "no stepper `belt-q` (steppers: belt-a, belt-b"),
        ("belt-a", 16, "0..=15"),
    ] {
        let e = m.set_tmc_field(s, TmcField::Toff, v).unwrap_err();
        assert!(matches!(e, MachineError::Refused(_)), "{e:?}");
        assert!(e.to_string().contains(says), "{e}");
    }
    assert_eq!(spi_chopconf(&sim, 0), chop);
    // A real driver reset while TOFF 0 is set (motor supply cycled: the
    // chip is back at its reset value, TOFF 0 too) is still caught: the
    // restore is refused, nothing is written, and the status check marks
    // the motor unconfigured as before.
    sim.device(0).tmc().lock().unwrap().spi[0]
        .as_mut()
        .unwrap()
        .power_cycle();
    let reset = spi_chopconf(&sim, 0);
    let e = m.set_tmc_field("belt-a", TmcField::Toff, 3).unwrap_err();
    assert!(matches!(e, MachineError::Refused(_)), "{e:?}");
    assert!(e.to_string().contains("reset"), "{e}");
    assert_eq!(spi_chopconf(&sim, 0), reset);
    m.with_devices(|devs, _| {
        assert!(kiseki_host::tmc5160::check_status(&mut devs[0].client, 0).is_err());
    });
    m.shutdown().unwrap();
    drop(m);
    sim.stop();
}

/// Sensorless homing rewrites CHOPCONF for its switch to StealthChop and
/// the homing current, and back: TOFF 0 stays through both. Only the
/// register writes are asserted: what the homing found with the motor
/// unpowered means nothing (the simulator's motor moves regardless).
#[test]
fn toff_survives_a_sensorless_homing_switch_and_restore() {
    let cfg = config("trident-manta-ebb36.kdl");
    let (m, sim) = bring_up(&cfg, &sim_opts([150.0, 150.0, 100.0]));
    let si = cfg
        .steppers
        .iter()
        .position(|s| s.name == "belt-a")
        .unwrap();
    let motor = usize::from(cfg.steppers[si].motor.index);
    let before = uart_chopconf(&sim, motor);
    toff(&m, "belt-a", 0);
    let n = sim.device(0).tmc().lock().unwrap().chips[motor]
        .writes
        .len();
    m.home(&[Axis::X]).unwrap();
    let t = sim.device(0).tmc();
    let t = t.lock().unwrap();
    let chops: Vec<u32> = t.chips[motor].writes[n..]
        .iter()
        .filter(|w| w.0 == CHOPCONF)
        .map(|w| w.1)
        .collect();
    assert!(!chops.is_empty(), "the homing switch wrote CHOPCONF");
    assert!(chops.iter().all(|c| c & 0xF == 0), "{chops:x?}");
    assert_eq!(t.chips[motor].raw(CHOPCONF), before & !0xF);
    drop(t);
    m.shutdown().unwrap();
    drop(m);
    sim.stop();
}

/// How long `f` takes on the machine's clock.
fn timed<T>(m: &Machine, f: impl FnOnce() -> T) -> (T, std::time::Duration) {
    let clk = m.clock().clone();
    let t0 = clk.now();
    let r = f();
    (r, clk.elapsed(t0))
}

/// A failure after the register write (the CHOPCONF write lost on the
/// restore of the Sovol's Z): the machine faults, the motor is released,
/// every axis unhomed, no TOFF is kept for the stepper. The recover lands
/// in Connected (the driver lost its configuration), where `SET_TMC_FIELD`
/// is refused and no warning advises it; bring-up writes the config's
/// TOFF.
#[test]
fn a_failure_after_the_write_faults_releases_and_bring_up_restores() {
    let cfg = config("sovol-zero-sim.kdl");
    let (m, sim) = bring_up(&cfg, &sim_opts([75.0, 75.0, 20.0]));
    m.home(&[Axis::X, Axis::Y, Axis::Z]).unwrap();
    let before = uart_chopconf(&sim, 2);
    toff(&m, "stepper-z", 0);
    {
        let t = sim.device(0).tmc();
        let mut t = t.lock().unwrap();
        let b = t.chips[2].writes.len();
        t.chips[2].lose_write_at = Some(b);
    }
    let e = m.set_tmc_field("stepper-z", TmcField::Toff, 5).unwrap_err();
    assert!(matches!(e, MachineError::Faulted(_)), "{e:?}");
    assert!(e.to_string().contains("TOFF 0 -> 5"), "{e}");
    assert!(matches!(m.state(), State::Faulted(_)));
    assert_eq!(m.homed(), [false; 3]);
    assert!(!sim.device(0).outputs().enabled[2]);
    assert_eq!(m.recover().unwrap(), State::Connected);
    let w = m.take_warnings().join("\n");
    assert!(!w.contains("SET_TMC_FIELD"), "{w}");
    let e = m.set_tmc_field("stepper-z", TmcField::Toff, 5).unwrap_err();
    assert!(
        matches!(
            &e,
            MachineError::State {
                state: State::Connected,
                ..
            }
        ),
        "{e:?}"
    );
    m.configure().unwrap();
    assert_eq!(m.state(), State::Configured);
    assert_eq!(uart_chopconf(&sim, 2), before);
    // No override left: the value before is the config's.
    let r = toff(&m, "stepper-z", 5);
    assert_eq!(r.previous, 5);
    m.shutdown().unwrap();
    drop(m);
    sim.stop();
}

/// Bring-up again (what a reload or the Connected path runs) writes the
/// config's TOFF and drops the override.
#[test]
fn bring_up_again_drops_the_override() {
    let cfg = config("sovol-zero-sim.kdl");
    let (m, sim) = bring_up(&cfg, &sim_opts([75.0, 75.0, 20.0]));
    let before = spi_chopconf(&sim, 0);
    toff(&m, "belt-a", 0);
    assert_eq!(spi_chopconf(&sim, 0), before & !0xF);
    m.disable().unwrap();
    m.configure().unwrap();
    assert_eq!(m.state(), State::Configured);
    assert_eq!(spi_chopconf(&sim, 0), before);
    let r = toff(&m, "belt-a", 3);
    assert_eq!(r.previous, 3);
    assert!(r.unhomed.is_empty());
    m.shutdown().unwrap();
    drop(m);
    sim.stop();
}

/// The settle wait: powering a StealthChop motor again (the Sovol's Z)
/// waits the enable settle time; switching it off, or powering a
/// SpreadCycle motor (a belt), does not. A halt during the wait ends it
/// within one 20 ms step and faults the machine.
#[test]
fn the_settle_wait_runs_for_stealthchop_only_and_a_halt_ends_it() {
    let cfg = config("sovol-zero-sim.kdl");
    let (m, sim) = bring_up(&cfg, &sim_opts([75.0, 75.0, 20.0]));
    let m = std::sync::Arc::new(m);
    let settle = MachineOptions::default().settle;
    let (_, off) = timed(&m, || toff(&m, "stepper-z", 0));
    let (_, on) = timed(&m, || toff(&m, "stepper-z", 5));
    assert!(off < settle, "{off:?}");
    assert!(on >= settle, "{on:?}");
    toff(&m, "belt-a", 0);
    let (_, belt) = timed(&m, || toff(&m, "belt-a", 3));
    assert!(belt < settle, "{belt:?}");
    // A halt in the middle of the wait.
    toff(&m, "stepper-z", 0);
    let clk = m.clock().clone();
    let m2 = m.clone();
    let j = clk
        .spawn("set", move || {
            m2.set_tmc_field("stepper-z", TmcField::Toff, 5)
        })
        .unwrap();
    clk.sleep(off + std::time::Duration::from_millis(50));
    let t = clk.now();
    m.halt("stop");
    assert!(
        clk.elapsed(t) <= std::time::Duration::from_millis(25),
        "{:?}",
        clk.elapsed(t)
    );
    assert!(j.join().unwrap().is_err());
    match m.state() {
        State::Faulted(r) => assert_eq!(r, "stop"),
        s => panic!("{s:?}"),
    }
    m.shutdown().unwrap();
    drop(m);
    sim.stop();
}

/// The extruder's motor enters no axis: nothing to unhome either way.
#[test]
fn the_extruder_unhomes_nothing() {
    let cfg = config("sovol-zero-sim.kdl");
    let (m, sim) = bring_up(&cfg, &sim_opts([75.0, 75.0, 20.0]));
    m.home(&[Axis::X, Axis::Y, Axis::Z]).unwrap();
    let r = toff(&m, "extruder", 0);
    assert!(r.drives.is_empty() && r.unhomed.is_empty());
    let r = toff(&m, "extruder", 5);
    assert!(r.drives.is_empty() && r.unhomed.is_empty());
    assert_eq!(m.homed(), [true; 3]);
    m.shutdown().unwrap();
    drop(m);
    sim.stop();
}

/// One of four Z motors: off, Z moves, on again: Z alone unhomed.
#[test]
fn restoring_one_of_several_z_motors_unhomes_z_only() {
    let cfg = config("corexy-4z-ebb36.kdl");
    let (m, sim) = bring_up(&cfg, &sim_opts([150.0, 150.0, 20.0]));
    m.home(&[]).unwrap();
    let r = toff(&m, "z-rear-left", 0);
    assert_eq!(r.drives, [Axis::Z]);
    m.move_to([None, None, Some(30.0)], 10.0).unwrap();
    assert_eq!(m.homed(), [true; 3]);
    let r = toff(&m, "z-rear-left", 5);
    assert_eq!(r.unhomed, [Axis::Z]);
    assert_eq!(m.homed(), [true, true, false]);
    m.shutdown().unwrap();
    drop(m);
    sim.stop();
}

/// Refused by machine state, nothing written: before bring-up
/// (Connected), during an accelerometer recording (Ready and Configured)
/// and during a resonance measurement.
#[test]
fn refused_before_bring_up_and_while_recording_or_measuring() {
    // Connected.
    let cfg = config("sovol-zero-sim.kdl");
    let so = sim_opts([75.0, 75.0, 20.0]);
    let (sim, links) = SimPrinter::spawn(&cfg, &so).unwrap();
    let m = Machine::connect(cfg.clone(), links, MachineOptions::default()).unwrap();
    assert_eq!(m.state(), State::Connected);
    let e = m.set_tmc_field("belt-a", TmcField::Toff, 0).unwrap_err();
    assert!(
        matches!(
            &e,
            MachineError::State {
                state: State::Connected,
                ..
            }
        ),
        "{e:?}"
    );
    m.shutdown().unwrap();
    drop(m);
    sim.stop();

    // A recording and a measurement, on the CoreXY with an accelerometer.
    let cfg = config("corexy-accel-ebb36.kdl");
    let mut so = sim_opts([150.0, 150.0, 20.0]);
    so.accel_spec = Some(kiseki_sim::SimAccelSpec::default());
    let (sim, links) = SimPrinter::spawn(&cfg, &so).unwrap();
    let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
    let si = cfg
        .steppers
        .iter()
        .position(|s| s.name == "belt-a")
        .unwrap();
    let motor = usize::from(cfg.steppers[si].motor.index);
    let writes = |sim: &SimPrinter| {
        sim.device(0).tmc().lock().unwrap().chips[motor]
            .writes
            .len()
    };
    let req = AccelRecordRequest {
        accel: "toolhead".into(),
        rate_hz: 800,
        range_g: 16,
        seconds: 2.0,
    };
    let clk = sim.clock().clone();
    for ready in [false, true] {
        if ready {
            m.enable().unwrap();
            m.home(&[]).unwrap();
            m.move_to([Some(150.0), Some(150.0), None], 100.0).unwrap();
        }
        let n = writes(&sim);
        let e = std::thread::scope(|s| {
            let h = clk
                .spawn_scoped(s, "record", || m.accel_record(&req, &mut |_| {}))
                .unwrap();
            clk.sleep(std::time::Duration::from_millis(500));
            let e = m.set_tmc_field("belt-a", TmcField::Toff, 0).unwrap_err();
            h.join().unwrap().unwrap();
            e
        });
        assert!(matches!(e, MachineError::Refused(_)), "{e:?}");
        assert!(
            e.to_string()
                .contains("an accelerometer recording is running"),
            "{e}"
        );
        assert_eq!(writes(&sim), n);
    }
    let n = writes(&sim);
    let e = std::thread::scope(|s| {
        let h = clk
            .spawn_scoped(s, "measure", || {
                m.resonance_measure(
                    &MeasureRequest {
                        axis: Some(Axis::X),
                        f_min: Some(20.0),
                        f_max: Some(40.0),
                        ..Default::default()
                    },
                    &mut |_| {},
                )
            })
            .unwrap();
        clk.sleep(std::time::Duration::from_secs(1));
        let e = m.set_tmc_field("belt-a", TmcField::Toff, 0).unwrap_err();
        // Its own result (the simulated fit) is not what this test is about.
        let _ = h.join().unwrap();
        e
    });
    assert!(matches!(e, MachineError::Refused(_)), "{e:?}");
    assert!(
        e.to_string().contains("a resonance measurement is running"),
        "{e}"
    );
    assert_eq!(writes(&sim), n);
    m.shutdown().unwrap();
    drop(m);
    sim.stop();
}

/// A failure after the write whose "mark unconfigured" fails too (the
/// device refuses it): the device still says the driver is configured,
/// yet the recover does not end in Ready with the driver's bridges off and
/// no value kept; it lands in Connected, and bring-up writes the config.
#[test]
fn a_failure_after_the_write_with_the_mark_refused_still_needs_bring_up() {
    use kiseki_proto::{DriverConfiguredEp, DriverError, EndpointId};
    use kiseki_sim::RequestFate;
    let cfg = config("sovol-zero-sim.kdl");
    let (m, sim) = bring_up(&cfg, &sim_opts([75.0, 75.0, 20.0]));
    m.home(&[Axis::X, Axis::Y, Axis::Z]).unwrap();
    let before = uart_chopconf(&sim, 2);
    toff(&m, "stepper-z", 0);
    {
        let t = sim.device(0).tmc();
        let mut t = t.lock().unwrap();
        let b = t.chips[2].writes.len();
        t.chips[2].lose_write_at = Some(b);
    }
    let refused = std::sync::Arc::new(std::sync::Mutex::new(0usize));
    let r2 = refused.clone();
    // Only during the failing call: its one DriverConfigured request is
    // the mark after the failure.
    sim.device(0).hook_requests(Some(Box::new(move |key, _| {
        if key != DriverConfiguredEp::REQ_ID {
            return RequestFate::Pass;
        }
        *r2.lock().unwrap() += 1;
        RequestFate::answer(&Err::<(), _>(DriverError::Busy))
    })));
    let e = m.set_tmc_field("stepper-z", TmcField::Toff, 5).unwrap_err();
    sim.device(0).hook_requests(None);
    assert!(*refused.lock().unwrap() > 0, "the mark was not attempted");
    assert!(matches!(e, MachineError::Faulted(_)), "{e:?}");
    assert!(
        e.to_string().contains("marking it unconfigured failed"),
        "{e}"
    );
    // The device still says configured.
    m.with_devices(|devs, _| {
        assert!(devs[0].client.driver_info(2).unwrap().unwrap().configured);
    });
    assert_eq!(uart_chopconf(&sim, 2) & 0xF, 0);
    assert_eq!(m.recover().unwrap(), State::Connected);
    assert_eq!(m.homed(), [false; 3]);
    let outs = sim.device(0).outputs();
    assert!(outs.enabled.iter().all(|e| !e), "{:?}", outs.enabled);
    m.configure().unwrap();
    assert_eq!(m.state(), State::Configured);
    assert_eq!(uart_chopconf(&sim, 2), before);
    assert_eq!(toff(&m, "stepper-z", 5).previous, 5);
    m.shutdown().unwrap();
    drop(m);
    sim.stop();
}
