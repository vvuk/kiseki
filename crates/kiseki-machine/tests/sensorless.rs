// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Sensorless homing (TMC2209 StallGuard4 on DIAG) on the simulator, in
//! virtual time: the Trident example (CoreXY, A/B socket modules on the
//! Octopus, SpreadCycle switched to StealthChop for homing and back), an
//! Ender 3 variant (soldered TMC2209s on the SKR's shared UART), and the
//! failure paths (never stalls, stalls at once, DIAG active at arm).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

mod common;
use common::*;
use kiseki_config::Axis;
use kiseki_machine::*;
use kiseki_sim::{InputSource, StallFault};

const GCONF: u8 = 0x00;
const SPREAD: u32 = 1 << 2;

fn trident() -> kiseki_config::PrinterConfig {
    config("trident-manta-ebb36.kdl")
}

/// Motor indices of belt-b, belt-a on the Manta (M1, M2).
const AB: [usize; 2] = [0, 1];

fn gconf_writes(sim: &kiseki_machine::sim::SimPrinter, motor: usize) -> Vec<u32> {
    let t = sim.device(0).tmc();
    let t = t.lock().unwrap();
    t.chips[motor]
        .writes
        .iter()
        .filter(|w| w.0 == GCONF)
        .map(|w| w.1)
        .collect()
}

#[test]
fn trident_homes_x_and_y_on_stallguard_and_restores_spreadcycle() {
    let cfg = trident();
    let (m, sim) = bring_up(&cfg, &sim_opts([150.0, 150.0, 100.0]));
    {
        let t = sim.device(0).tmc();
        let t = t.lock().unwrap();
        for i in AB {
            let c = &t.chips[i];
            assert_eq!(c.raw(0x40), 100, "SGTHRS motor {i}");
            // TCOOLTHRS: TSTEP at half the homing speed, 20 mm/s on 40 mm
            // pulleys = 0.5 rev/s x 200 full steps x 256: 12 MHz / 25600,
            // 468.75 rounded.
            assert_eq!(c.raw(0x14), 469, "TCOOLTHRS motor {i}");
            assert_eq!(c.raw(0x13), 0, "TPWMTHRS motor {i}");
            assert!(c.raw(GCONF) & SPREAD != 0, "prints in SpreadCycle");
        }
    }
    let reps = m.home(&[Axis::X, Axis::Y]).unwrap();
    assert_eq!(reps.len(), 2);
    for r in &reps {
        assert_eq!(r.approaches.len(), 1, "one approach: {r:?}");
        // Local stop (DIAG and motors on the Manta): tiny overshoot.
        assert!(r.approaches[0].overshoot < 0.05, "{r:?}");
    }
    // Physically at position - retract on both axes: the stop covered A
    // and B (a motor that kept running would have moved the head off).
    let th = sim.toolhead();
    assert!((th[0] - 240.0).abs() < 0.05, "{th:?}");
    assert!((th[1] - 240.0).abs() < 0.05, "{th:?}");
    let truths = sim.truths();
    assert!(truths.iter().any(|t| t.axis == Axis::X));
    assert!(truths.iter().any(|t| t.axis == Axis::Y));
    // Each homing switched its DIAG motor to StealthChop and back; the
    // other belt motor was not rewritten.
    for (i, motor) in AB.iter().enumerate() {
        let g = gconf_writes(&sim, *motor);
        assert_eq!(
            g.len(),
            3,
            "motor {motor}: setup, StealthChop, SpreadCycle: {g:x?}"
        );
        assert!(
            g[0] & SPREAD != 0 && g[1] & SPREAD == 0 && g[2] & SPREAD != 0,
            "{i}: {g:x?}"
        );
    }
    assert!(sim.device(0).outputs().enabled[0] && sim.device(0).outputs().enabled[1]);
    assert_eq!(m.state(), State::Ready);
    // Homed: a move lands where asked.
    m.move_to([Some(100.0), Some(120.0), None], 1e4).unwrap();
    let th = sim.toolhead();
    assert!(
        (th[0] - 100.0).abs() < 0.05 && (th[1] - 120.0).abs() < 0.05,
        "{th:?}"
    );
    drop(m);
    sim.stop();
}

#[test]
fn a_stall_never_detected_ends_at_the_travel_bound_and_restores() {
    let cfg = trident();
    let (m, sim) = bring_up(&cfg, &sim_opts([150.0, 150.0, 100.0]));
    sim.device(0).tmc().lock().unwrap().chips[0].stall_fault = StallFault::NeverStalls;
    let e = m.home(&[Axis::X]).unwrap_err().to_string();
    assert!(e.contains("no stall detected"), "{e}");
    let g = gconf_writes(&sim, 0);
    assert_eq!(g.len(), 3, "restored after the failure: {g:x?}");
    assert!(g[2] & SPREAD != 0);
    // At most travel + 2 x retract (420 mm) from 150 mm.
    assert!(sim.toolhead()[0] <= 150.0 + 420.0 + 0.1);
    assert_eq!(m.state(), State::Ready);
    drop(m);
    sim.stop();
}

#[test]
fn a_stall_during_acceleration_twice_is_an_error() {
    let cfg = trident();
    let (m, sim) = bring_up(&cfg, &sim_opts([150.0, 150.0, 100.0]));
    sim.device(0).tmc().lock().unwrap().chips[1].stall_fault = StallFault::StallsImmediately;
    let e = m.home(&[Axis::Y]).unwrap_err().to_string();
    assert!(e.contains("before the move reached its speed"), "{e}");
    let g = gconf_writes(&sim, 1);
    assert!(g.last().unwrap() & SPREAD != 0, "restored: {g:x?}");
    drop(m);
    sim.stop();
}

#[test]
fn diag_active_at_standstill_is_refused_before_any_motion() {
    let cfg = trident();
    let (m, sim) = bring_up(&cfg, &sim_opts([150.0, 150.0, 100.0]));
    let x = cfg.axis(Axis::X).endstop.clone().unwrap();
    sim.device(0)
        .set_input(usize::from(x.index), InputSource::Level(true));
    let before = sim.motor_steps();
    let e = m.home(&[Axis::X]).unwrap_err().to_string();
    assert!(e.contains("reads active at standstill"), "{e}");
    assert_eq!(sim.motor_steps(), before, "nothing moved");
    assert_eq!(gconf_writes(&sim, 0).len(), 1, "no chopper switch");
    drop(m);
    sim.stop();
}

/// The Ender 3 example with X homed sensorless on the SKR's soldered
/// TMC2209 (StealthChop already: no switch), DIAG through the X-DIAG jumper.
#[test]
fn ender3_x_homes_sensorless_on_the_shared_uart() {
    let t = ender_z_switch()
        .replace("jumper \"X-DIAG\" off", "jumper \"X-DIAG\" on")
        .replacen(
            "endstop \"main:X-STOP\" trigger=\"high\"",
            "endstop stall=\"stepper-x\" threshold=60",
            1,
        )
        .replacen("        second-speed 5\n", "", 1);
    let cfg = config_text("sensorless-ender3", &t);
    assert!(cfg.axis(Axis::X).stall.is_some());
    let (m, sim) = bring_up(&cfg, &sim_opts([100.0, 100.0, 50.0]));
    let r = m.home(&[Axis::X]).unwrap();
    assert_eq!(r[0].approaches.len(), 1);
    let h = cfg.axis(Axis::X).homing.clone().unwrap();
    let want = h.position
        - h.retract
            * if h.direction == kiseki_config::Direction::Min {
                -1.0
            } else {
                1.0
            };
    assert!(
        (sim.toolhead()[0] - want).abs() < 0.05,
        "{:?}",
        sim.toolhead()
    );
    let x = cfg
        .steppers
        .iter()
        .position(|s| s.name == "stepper-x")
        .unwrap();
    let motor = usize::from(cfg.steppers[x].motor.index);
    assert_eq!(gconf_writes(&sim, motor).len(), 1, "StealthChop: no switch");
    drop(m);
    sim.stop();
}

/// Bring-up refuses an axis speed the device cannot step: the Trident with
/// 0.9 degree A/B motors at 128 microsteps (1280 steps/mm) and 300 mm/s
/// needs 384k steps/s, above the Octopus H723's 16 steps/tick x 20 kHz.
#[test]
fn bring_up_refuses_an_axis_speed_above_the_device_step_rate() {
    let mut cfg = trident();
    for s in cfg.steppers.iter_mut().filter(|s| s.role.moves(Axis::X)) {
        s.full_steps = 400;
        s.microsteps = 128;
    }
    let mut so = sim_opts([150.0, 150.0, 100.0]);
    so.max_steps_per_tick = Some(16);
    let (sim, links) = kiseki_machine::sim::SimPrinter::spawn(&cfg, &so).unwrap();
    match Machine::start(cfg.clone(), links, MachineOptions::default()) {
        Err(e @ MachineError::StepRate { .. }) => {
            let t = e.to_string();
            assert!(t.contains("belt-"), "{t}");
        }
        Err(e) => panic!("other error: {e}"),
        Ok(_) => panic!("bring-up accepted 384k steps/s"),
    }
    sim.stop();
}

/// Run `f` (homing) on a thread and do `act` after `after` of virtual
/// time, mid-approach; the homing result.
fn home_and<R: Send>(
    m: &Machine,
    axis: Axis,
    after: std::time::Duration,
    act: impl FnOnce() -> R,
) -> (Result<Vec<HomingReport>, MachineError>, R) {
    std::thread::scope(|s| {
        let h = m
            .clock()
            .spawn_scoped(s, "home", || m.home(&[axis]))
            .unwrap();
        m.clock().sleep(after);
        let r = act();
        (h.join().unwrap(), r)
    })
}

/// M1: once the motor has been released for the chopper switch, a failed
/// register write faults the machine (heaters off, homed cleared): it never
/// stays Ready with the DIAG motor off and the other axis still homed.
#[test]
fn a_failed_chopper_switch_faults_the_machine() {
    let cfg = trident();
    let (m, sim) = bring_up(&cfg, &sim_opts([150.0, 150.0, 100.0]));
    m.home(&[Axis::Y]).unwrap();
    assert!(m.homed()[1]);
    sim.device(0).tmc().lock().unwrap().chips[0].fault = kiseki_sim::TmcFault::DropWrites;
    let before = sim.motor_steps();
    let e = m.home(&[Axis::X]).unwrap_err();
    assert!(matches!(e, MachineError::Faulted(_)), "{e:?}");
    assert!(e.to_string().contains("StealthChop"), "{e}");
    assert!(matches!(m.state(), State::Faulted(_)), "{:?}", m.state());
    assert_eq!(m.homed(), [false; 3], "a fault clears every homed axis");
    assert!(
        !sim.device(0).outputs().enabled[0],
        "the DIAG motor stays released"
    );
    assert_eq!(sim.motor_steps(), before, "nothing moved");
    drop(m);
    sim.stop();
}

/// M2: a driver error raising DIAG mid-approach is a fault with the
/// driver's status in the message, never a home position.
#[test]
fn a_driver_error_during_the_approach_faults_instead_of_homing() {
    use kiseki_sim::DriverFlag;
    for (flag, want) in [
        (DriverFlag::Overtemperature, "overtemperature"),
        (DriverFlag::ShortToGround, "short to ground"),
        (DriverFlag::ChargePump, "charge pump undervoltage"),
        (DriverFlag::Reset, "reset"),
    ] {
        let cfg = trident();
        let (m, sim) = bring_up(&cfg, &sim_opts([150.0, 150.0, 100.0]));
        m.home(&[Axis::Y]).unwrap();
        sim.device(0).tmc().lock().unwrap().chips[0].error_when_moving = Some(flag);
        let e = m.home(&[Axis::X]).unwrap_err();
        let t = e.to_string();
        assert!(matches!(e, MachineError::Faulted(_)), "{flag:?}: {e:?}");
        assert!(
            t.contains("not a stall") && t.contains(want),
            "{flag:?}: {t}"
        );
        assert!(matches!(m.state(), State::Faulted(_)));
        assert_eq!(m.homed(), [false; 3], "{flag:?}");
        assert!(
            sim.truths().iter().all(|t| t.axis != Axis::X),
            "{flag:?}: X never reached its end"
        );
        // The restore ran (or was tried) on the faulted machine without
        // energising the motor.
        assert!(!sim.device(0).outputs().enabled[0], "{flag:?}");
        drop(m);
        sim.stop();
    }
}

/// M3 (b): the restore after the approach fails (writes lost) -> Faulted,
/// the DIAG motor left released.
#[test]
fn a_failed_spreadcycle_restore_faults_and_leaves_the_motor_off() {
    let cfg = trident();
    let (m, sim) = bring_up(&cfg, &sim_opts([150.0, 150.0, 100.0]));
    sim.device(0).tmc().lock().unwrap().chips[0].fault_after_stall =
        Some(kiseki_sim::TmcFault::DropWrites);
    let e = m.home(&[Axis::X]).unwrap_err();
    assert!(matches!(e, MachineError::Faulted(_)), "{e:?}");
    assert!(e.to_string().contains("restoring SpreadCycle"), "{e}");
    assert!(matches!(m.state(), State::Faulted(_)));
    assert_eq!(m.homed(), [false; 3]);
    assert!(!sim.device(0).outputs().enabled[0]);
    let g = gconf_writes(&sim, 0);
    assert_eq!(
        g.len(),
        2,
        "setup and StealthChop; the restore was lost: {g:x?}"
    );
    drop(m);
    sim.stop();
}

/// M3 (a): abort during the approach: Faulted (abort is a fault), the
/// restore to SpreadCycle still runs, the motor is not energised again.
#[test]
fn abort_during_the_approach_restores_spreadcycle_without_re_enabling() {
    let cfg = trident();
    let (m, sim) = bring_up(&cfg, &sim_opts([150.0, 150.0, 100.0]));
    m.home(&[Axis::Y]).unwrap();
    let (r, at) = home_and(&m, Axis::X, std::time::Duration::from_millis(1000), || {
        let at = sim.toolhead()[0];
        m.abort();
        at
    });
    let e = r.unwrap_err();
    assert!(matches!(e, MachineError::Faulted(_)), "{e:?}");
    assert!(at > 150.5 && at < 290.0, "aborted mid-approach at {at}");
    assert!(matches!(m.state(), State::Faulted(_)));
    assert_eq!(m.homed(), [false; 3]);
    assert!(sim.truths().iter().all(|t| t.axis != Axis::X));
    let g = gconf_writes(&sim, 0);
    assert_eq!(g.len(), 3, "setup, StealthChop, restore: {g:x?}");
    assert!(g[2] & SPREAD != 0, "{g:x?}");
    assert!(!sim.device(0).outputs().enabled[0], "not re-enabled");
    drop(m);
    sim.stop();
}

/// M3 (c): a device fault during the approach: Faulted, the DIAG motor not
/// re-enabled, the restore attempted.
#[test]
fn a_device_fault_during_the_approach_faults_and_does_not_re_enable() {
    let cfg = trident();
    let (m, sim) = bring_up(&cfg, &sim_opts([150.0, 150.0, 100.0]));
    // A thermal sensor opening on the mainboard: the device raises a fault
    // while the stop group is armed (Outcome::Fault).
    let (r, ()) = home_and(&m, Axis::X, std::time::Duration::from_millis(1000), || {
        sim.device(0).thermal().lock().unwrap().channel_fault[0] =
            Some(kiseki_sim::ChannelFault::Open);
    });
    let e = r.unwrap_err();
    assert!(matches!(e, MachineError::Faulted(_)), "{e:?}");
    assert!(matches!(m.state(), State::Faulted(_)));
    assert_eq!(m.homed(), [false; 3]);
    let g = gconf_writes(&sim, 0);
    assert_eq!(g.len(), 3, "setup, StealthChop, restore: {g:x?}");
    assert!(g[1] & SPREAD == 0 && g[2] & SPREAD != 0, "{g:x?}");
    println!("GCONF writes after the device fault: {g:x?}; error: {e}");
    assert!(!sim.device(0).outputs().enabled[0], "not re-enabled");
    drop(m);
    sim.stop();
}

/// M3: the device refuses (`Busy`) a driver register write while a stop
/// group is armed, and the host setup surfaces it as an error; once the
/// group is disarmed the same setup goes through.
#[test]
fn a_register_write_while_a_stop_group_is_armed_is_refused() {
    let cfg = trident();
    let (m, sim) = bring_up(&cfg, &sim_opts([150.0, 150.0, 100.0]));
    let writes = || gconf_writes(&sim, 0).len();
    let n0 = writes();
    m.with_devices(|devs, _| {
        let c = &mut devs[0].client;
        c.enable_motor(0, false).unwrap();
        let g = kiseki_proto::GroupRef { group: 7, seq: 1 };
        c.request::<kiseki_proto::GroupJoinEp>(&kiseki_proto::GroupJoin {
            group: g,
            motors: 0b10,
            keepalive_ticks: 0,
        })
        .unwrap()
        .unwrap();
        let s = kiseki_host::tmc2209::Settings::new(0.11, 0.8);
        let e = kiseki_host::tmc2209::setup(c, 0, &s)
            .unwrap_err()
            .to_string();
        assert!(e.contains("Busy"), "{e}");
        c.request::<kiseki_proto::GroupDisarmEp>(&g).unwrap();
        kiseki_host::tmc2209::setup(c, 0, &s).unwrap();
    });
    assert_eq!(writes(), n0 + 1, "only the setup after the disarm wrote");
    drop(m);
    sim.stop();
}

fn config_errors(test: &str, text: &str) -> String {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("machine-{test}"));
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("printer.kdl");
    std::fs::write(&f, text).unwrap();
    match kiseki_config::PrinterConfig::load(&f, &opts()) {
        Ok(_) => panic!("{test}: accepted"),
        Err(e) => format!("{e:?}"),
    }
}

fn trident_text() -> String {
    std::fs::read_to_string(root().join("configs/printers/trident-manta-ebb36.kdl")).unwrap()
}

/// One stepper as the stall stepper of two axes: a dedicated message.
#[test]
fn one_stall_stepper_for_two_axes_is_refused() {
    let t = trident_text().replacen(
        "endstop stall=\"belt-b\" threshold=100",
        "endstop stall=\"belt-a\" threshold=100",
        1,
    );
    let e = config_errors("stall-dup", &t);
    assert!(e.contains("already the stall stepper of axis X"), "{e}");
    assert!(
        !e.contains("already claimed"),
        "no generic pin message: {e}"
    );
}

/// A stall stepper whose board does not route DIAG (the EBB36 motor).
#[test]
fn a_stall_stepper_without_a_diag_route_is_refused() {
    let t = trident_text()
        .replacen("motor=\"main:M1\"", "motor=\"tool:E\"", 1)
        .replacen(
            "stepper \"extruder\" motor=\"tool:E\"",
            "stepper \"extruder\" motor=\"main:M6\"",
            1,
        );
    let e = config_errors("stall-nodiag", &t);
    assert!(e.contains("does not route the DIAG output"), "{e}");
}

/// TPWMTHRS on a SpreadCycle stall stepper: not written at bring-up (no
/// effect in SpreadCycle), 0 for the StealthChop homing, the chip's OTP
/// default (decoded from OTP_READ) back with the restore.
#[test]
fn tpwmthrs_is_zero_only_while_homing_and_restored_from_otp() {
    const TPWMTHRS: u8 = 0x13;
    let cfg = trident();
    let (m, sim) = bring_up(&cfg, &sim_opts([150.0, 150.0, 100.0]));
    let tp = |sim: &kiseki_machine::sim::SimPrinter| -> Vec<u32> {
        let t = sim.device(0).tmc();
        let t = t.lock().unwrap();
        t.chips[0]
            .writes
            .iter()
            .filter(|w| w.0 == TPWMTHRS)
            .map(|w| w.1)
            .collect()
    };
    assert!(tp(&sim).is_empty(), "bring-up leaves TPWMTHRS alone");
    // A part with OTP_TPWMTHRS = 5 (800).
    sim.device(0).tmc().lock().unwrap().chips[0].set_otp(5 << 13);
    m.home(&[Axis::X]).unwrap();
    assert_eq!(tp(&sim), vec![0, 800], "0 for homing, OTP default back");
    drop(m);
    sim.stop();
}

/// A clock model too poor for the stall device's limit after the retries
/// is a refusal (nothing was armed or sent), not a machine fault: the
/// machine stays Ready and the next command runs (ksk-94fx fix round).
#[test]
fn a_poor_clock_on_the_stall_device_is_a_refusal_not_a_fault() {
    let mut cfg = trident();
    cfg.devices[0].max_clock_uncertainty_us = 100;
    let (m, sim) = bring_up(&cfg, &sim_opts([150.0, 150.0, 100.0]));
    // The Manta's link turns noisy after bring-up: its model cannot get
    // under 100 us any more.
    let (jh, ju) = sim.jitter(0).unwrap();
    jh.set(std::time::Duration::from_micros(400));
    ju.set(std::time::Duration::from_micros(400));
    // Long enough for the clock service's re-syncs to take in the noise.
    sim.clock().sleep(std::time::Duration::from_secs(10));
    let e = m.home(&[Axis::X]).unwrap_err();
    let msg = e.to_string();
    assert!(matches!(e, MachineError::Refused(_)), "{e:?}");
    assert!(msg.contains("too poor") && msg.contains("retries"), "{msg}");
    assert_eq!(m.state(), State::Ready);
    // Nothing armed, the chopper restored, the axis unhomed.
    assert!(m.position().toolhead[0].is_none());
    assert_eq!(m.leftover_stop_state(), (vec![Some(0), Some(0)], 0));
    let g = gconf_writes(&sim, 0);
    assert!(g.last().unwrap() & SPREAD != 0, "restored: {g:x?}");
    drop(m);
    sim.stop();
}
