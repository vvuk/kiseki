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
    config("trident-octopus-ebb36.kdl")
}

/// Motor indices of belt-a, belt-b on the Octopus (MOTOR0, MOTOR1).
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
            assert_eq!(c.raw(0x40), 80, "SGTHRS motor {i}");
            // TCOOLTHRS: TSTEP at half the homing speed, 25 mm/s on 40 mm
            // pulleys = 0.625 rev/s x 200 full steps x 256: 12 MHz / 32000.
            assert_eq!(c.raw(0x14), 375, "TCOOLTHRS motor {i}");
            assert_eq!(c.raw(0x13), 0, "TPWMTHRS motor {i}");
            assert!(c.raw(GCONF) & SPREAD != 0, "prints in SpreadCycle");
        }
    }
    let reps = m.home(&[Axis::X, Axis::Y]).unwrap();
    assert_eq!(reps.len(), 2);
    for r in &reps {
        assert_eq!(r.approaches.len(), 1, "one approach: {r:?}");
        // Local stop (DIAG and motors on the Octopus): tiny overshoot.
        assert!(r.approaches[0].overshoot < 0.05, "{r:?}");
    }
    // Physically at position - retract on both axes: the stop covered A
    // and B (a motor that kept running would have moved the head off).
    let th = sim.toolhead();
    assert!((th[0] - 295.0).abs() < 0.05, "{th:?}");
    assert!((th[1] - 295.0).abs() < 0.05, "{th:?}");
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
    // At most travel + 2 x retract (310 mm) from 150 mm.
    assert!(sim.toolhead()[0] <= 150.0 + 310.0 + 0.1);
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
            "endstop stall=\"x\" threshold=60",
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
    let x = cfg.steppers.iter().position(|s| s.name == "x").unwrap();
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
