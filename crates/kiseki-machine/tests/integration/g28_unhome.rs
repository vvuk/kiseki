// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A failed homing unhomes every axis (user decision 2026-12-06,
//! `docs/host-architecture.md` "Homing", failure): one test per way a
//! homing can fail after it started moving, the multi-axis case, and the
//! refusals that change nothing. Simulator, virtual time.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common;
use common::*;
use kiseki_config::Axis;
use kiseki_machine::sim::SimPrinter;
use kiseki_machine::*;
use kiseki_sim::{InputSource, SimEddyProbeFault, StallFault};
use std::time::Duration;

/// The Ender 3 test fixture with a Z switch (no eddy probe), every axis
/// homed.
fn ender_switch_homed(test: &str) -> (kiseki_config::PrinterConfig, Machine, SimPrinter) {
    let cfg = config_text(test, &ender_z_switch());
    let (m, sim) = bring_up(&cfg, &sim_opts([100.0, 100.0, 50.0]));
    m.home(&[]).unwrap();
    assert_eq!(m.homed(), [true; 3]);
    (cfg, m, sim)
}

fn input(cfg: &kiseki_config::PrinterConfig, axis: Axis) -> usize {
    usize::from(cfg.axis(axis).endstop.as_ref().unwrap().index)
}

fn homing_err(r: Result<Vec<HomingReport>, MachineError>, has: &str) -> MachineError {
    let e = r.unwrap_err();
    println!("{e}");
    assert!(e.to_string().contains(has), "{e}");
    e
}

/// Switch: the trigger is never seen within the travel. Not a fault
/// (Ready), but every axis is unhomed, not only X.
#[test]
fn a_missed_trigger_unhomes_every_axis() {
    let (cfg, m, sim) = ender_switch_homed("g28-missed");
    sim.device(0)
        .set_input(input(&cfg, Axis::X), InputSource::Level(false));
    let e = homing_err(m.home(&[Axis::X]), "did not trigger");
    assert!(matches!(e, MachineError::Homing { axis: Axis::X, .. }));
    assert_eq!(m.state(), State::Ready, "not a fault");
    assert_eq!(m.homed(), [false; 3]);
    drop(m);
    sim.stop();
}

/// Switch: the endstop reads triggered, the back-off ran, and it still
/// reads triggered.
#[test]
fn an_endstop_stuck_triggered_after_the_back_off_unhomes_every_axis() {
    let (cfg, m, sim) = ender_switch_homed("g28-stuck");
    sim.device(0)
        .set_input(input(&cfg, Axis::Y), InputSource::Level(true));
    let before = sim.motor_steps();
    let e = homing_err(m.home(&[Axis::Y]), "stays triggered");
    assert!(matches!(e, MachineError::Homing { axis: Axis::Y, .. }));
    assert_ne!(sim.motor_steps(), before, "the back-off moved");
    assert_eq!(m.state(), State::Ready);
    assert_eq!(m.homed(), [false; 3]);
    drop(m);
    sim.stop();
}

/// A device halted from outside mid-approach: a fault (already unhomed
/// every axis before the decision; kept).
#[test]
fn a_device_halted_mid_approach_unhomes_every_axis() {
    let (cfg, m, sim) = ender_switch_homed("g28-halted");
    sim.device(0)
        .set_input(input(&cfg, Axis::X), InputSource::Level(false));
    // A fault counts as motion even before the approach reported back
    // (the G-code layer then clears the offsets of every named axis).
    let mut moved = false;
    let r = std::thread::scope(|s| {
        let h = m
            .clock()
            .spawn_scoped(s, "home", || m.home_moved(&[Axis::X], &mut moved))
            .unwrap();
        m.clock().sleep(Duration::from_millis(300));
        sim.device(0).halt_device();
        h.join().unwrap()
    });
    let e = homing_err(r, "halted");
    assert!(matches!(e, MachineError::Faulted(_)), "{e:?}");
    assert!(moved);
    assert_eq!(m.homed(), [false; 3]);
    drop(m);
    sim.stop();
}

/// Link loss (the device stops answering) mid-approach: a fault.
#[test]
fn a_link_loss_mid_approach_unhomes_every_axis() {
    let (cfg, m, sim) = ender_switch_homed("g28-link");
    sim.device(0)
        .set_input(input(&cfg, Axis::X), InputSource::Level(false));
    // A fault counts as motion even before the approach reported back
    // (the G-code layer then clears the offsets of every named axis).
    let mut moved = false;
    let r = std::thread::scope(|s| {
        let h = m
            .clock()
            .spawn_scoped(s, "home", || m.home_moved(&[Axis::X], &mut moved))
            .unwrap();
        m.clock().sleep(Duration::from_millis(300));
        sim.device(0).mute(true);
        let r = h.join().unwrap();
        sim.device(0).mute(false);
        r
    });
    let e = r.unwrap_err();
    println!("{e}");
    assert!(matches!(e, MachineError::Faulted(_)), "{e:?}");
    assert!(moved);
    assert_eq!(m.homed(), [false; 3]);
    drop(m);
    sim.stop();
}

/// Abort (cancel) mid-approach: a fault.
#[test]
fn an_abort_mid_approach_unhomes_every_axis() {
    let (cfg, m, sim) = ender_switch_homed("g28-abort");
    sim.device(0)
        .set_input(input(&cfg, Axis::X), InputSource::Level(false));
    // A fault counts as motion even before the approach reported back
    // (the G-code layer then clears the offsets of every named axis).
    let mut moved = false;
    let r = std::thread::scope(|s| {
        let h = m
            .clock()
            .spawn_scoped(s, "home", || m.home_moved(&[Axis::X], &mut moved))
            .unwrap();
        m.clock().sleep(Duration::from_millis(300));
        m.abort();
        h.join().unwrap()
    });
    let e = r.unwrap_err();
    println!("{e}");
    assert!(matches!(e, MachineError::Faulted(_)), "{e:?}");
    assert!(moved);
    assert_eq!(m.homed(), [false; 3]);
    drop(m);
    sim.stop();
}

/// Multi-axis: `G28 X Y` where X homes and Y then misses its trigger: X,
/// homed a moment ago by this command, is unhomed too, and so is Z, which
/// the command did not name.
#[test]
fn a_failure_on_the_second_axis_unhomes_the_first_and_the_unnamed() {
    let (cfg, m, sim) = ender_switch_homed("g28-second");
    sim.device(0)
        .set_input(input(&cfg, Axis::Y), InputSource::Level(false));
    let mut moved = false;
    let e = m.home_moved(&[Axis::X, Axis::Y], &mut moved).unwrap_err();
    println!("{e}");
    assert!(moved);
    assert!(matches!(e, MachineError::Homing { axis: Axis::Y, .. }));
    assert!(sim.truths().iter().any(|t| t.axis == Axis::X), "X homed");
    assert_eq!(m.homed(), [false; 3]);
    drop(m);
    sim.stop();
}

/// Multi-axis: a later axis whose plan is refused after an earlier axis
/// moved is not a refusal any more: every axis unhomed, a homing error.
#[test]
fn a_refusal_of_a_later_axis_after_motion_unhomes_every_axis() {
    let mut cfg = config_text("g28-later-refused", &ender_z_switch());
    // Z's approach is far too long to queue whole: refused by its plan check.
    cfg.axes[2].homing.as_mut().unwrap().speed = 0.001;
    let (m, sim) = bring_up(&cfg, &sim_opts([100.0, 100.0, 50.0]));
    // Alone, Z is refused before anything moves.
    let mut moved = true;
    let e = m.home_moved(&[Axis::Z], &mut moved).unwrap_err();
    assert!(matches!(e, MachineError::Refused(_)), "{e:?}");
    assert!(!moved);
    m.home(&[Axis::X]).unwrap();
    assert_eq!(m.homed(), [true, false, false]);
    let e = m.home_moved(&[Axis::Y, Axis::Z], &mut moved).unwrap_err();
    println!("{e}");
    assert!(moved);
    match &e {
        MachineError::Homing { axis: Axis::Z, msg } => {
            assert!(msg.contains("after this homing had moved"), "{msg}")
        }
        e => panic!("{e:?}"),
    }
    assert_eq!(m.homed(), [false; 3]);
    drop(m);
    sim.stop();
}

/// Refusals before anything moved change nothing: the homing plan
/// refused (`Refused`), and a plan check that answers with a homing error
/// (Z at an `xy-position` with X unhomed).
#[test]
fn a_refusal_before_motion_changes_nothing() {
    let mut cfg = config_text("g28-refused", &ender_z_switch());
    cfg.axes[0].homing.as_mut().unwrap().speed = 0.001;
    let (m, sim) = bring_up(&cfg, &sim_opts([100.0, 100.0, 50.0]));
    m.home(&[Axis::Y, Axis::Z]).unwrap();
    let before = sim.motor_steps();
    let mut moved = true;
    let e = m.home_moved(&[], &mut moved).unwrap_err();
    assert!(matches!(e, MachineError::Refused(_)), "{e:?}");
    assert!(!moved);
    assert_eq!(sim.motor_steps(), before);
    assert_eq!(m.homed(), [false, true, true]);
    drop(m);
    sim.stop();
    // The eddy probe fixture: Z homes at an xy-position, X and Y first.
    let cfg = config("ender3-skr-mini-test-fixture.kdl");
    let (m, sim) = bring_up(&cfg, &sim_opts([100.0, 100.0, 5.0]));
    m.home(&[Axis::Y]).unwrap();
    let before = sim.motor_steps();
    let e = m.home_moved(&[Axis::Z], &mut moved).unwrap_err();
    assert!(e.to_string().contains("home X and Y first"), "{e}");
    assert!(!moved);
    assert_eq!(sim.motor_steps(), before);
    assert_eq!(m.homed(), [false, true, false]);
    drop(m);
    sim.stop();
}

/// Sensorless: no stall within the travel (a homing error, not a fault).
#[test]
fn sensorless_no_stall_unhomes_every_axis() {
    let cfg = config("trident-manta-ebb36.kdl");
    let (m, sim) = bring_up(&cfg, &sim_opts([150.0, 150.0, 100.0]));
    m.home(&[]).unwrap();
    assert_eq!(m.homed(), [true; 3]);
    sim.device(0).tmc().lock().unwrap().chips[0].stall_fault = StallFault::NeverStalls;
    let e = homing_err(m.home(&[Axis::X]), "no stall detected");
    assert!(matches!(e, MachineError::Homing { .. }));
    assert_eq!(m.state(), State::Ready);
    assert_eq!(m.homed(), [false; 3]);
    drop(m);
    sim.stop();
}

/// Sensorless: a stall reported during the acceleration twice (the
/// back-off ran in between).
#[test]
fn sensorless_early_stall_twice_unhomes_every_axis() {
    let cfg = config("trident-manta-ebb36.kdl");
    let (m, sim) = bring_up(&cfg, &sim_opts([150.0, 150.0, 100.0]));
    m.home(&[]).unwrap();
    sim.device(0).tmc().lock().unwrap().chips[1].stall_fault = StallFault::StallsImmediately;
    homing_err(m.home(&[Axis::Y]), "before the move reached its speed");
    assert_eq!(m.state(), State::Ready);
    assert_eq!(m.homed(), [false; 3]);
    drop(m);
    sim.stop();
}

/// Eddy probe Z: lifted off the bed once and still reads near (a homing
/// error, not a fault): X and Y are unhomed too.
#[test]
fn eddy_probe_still_near_after_the_lift_unhomes_every_axis() {
    let cfg = config("ender3-skr-mini-test-fixture.kdl");
    // 1 mm above the simulated bed (0.37): below trigger + safe start.
    let (m, sim) = bring_up(&cfg, &sim_opts([100.0, 100.0, 1.37]));
    m.home(&[Axis::X, Axis::Y]).unwrap();
    m.clock().sleep(Duration::from_millis(50));
    sim.eddy_probe().unwrap().lock().unwrap().fault = SimEddyProbeFault::Stuck;
    let e = homing_err(m.home(&[Axis::Z]), "still reads near the bed");
    assert!(matches!(e, MachineError::Homing { .. }));
    assert_eq!(m.state(), State::Ready);
    assert_eq!(m.homed(), [false; 3]);
    drop(m);
    sim.stop();
}

/// Eddy probe Z: a probe error mid-approach (a fault).
#[test]
fn eddy_probe_error_mid_approach_unhomes_every_axis() {
    let cfg = config("ender3-skr-mini-test-fixture.kdl");
    let (m, sim) = bring_up(&cfg, &sim_opts([100.0, 100.0, 5.37]));
    m.home(&[Axis::X, Axis::Y]).unwrap();
    m.clock().sleep(Duration::from_millis(50));
    sim.eddy_probe().unwrap().lock().unwrap().fault = SimEddyProbeFault::Stuck;
    let e = homing_err(m.home(&[Axis::Z]), "stuck");
    assert!(matches!(e, MachineError::Faulted(_)), "{e:?}");
    assert_eq!(m.homed(), [false; 3]);
    drop(m);
    sim.stop();
}

/// Released motors are the only obstacle: homing enables them first and
/// then homes.
#[test]
fn homing_with_released_motors_enables_and_homes() {
    let cfg = config_text("g28-released", &ender_z_switch());
    let (m, sim) = bring_up(&cfg, &sim_opts([100.0, 100.0, 50.0]));
    m.disable().unwrap();
    assert_eq!(m.state(), State::Configured);
    m.home(&[]).unwrap();
    assert_eq!(m.state(), State::Ready);
    assert_eq!(m.homed(), [true; 3]);
    drop(m);
    sim.stop();
}

/// A faulted machine is still refused: the enable is for released motors
/// only.
#[test]
fn a_faulted_machine_still_refuses_homing() {
    let cfg = config_text("g28-faulted", &ender_z_switch());
    let (m, sim) = bring_up(&cfg, &sim_opts([100.0, 100.0, 50.0]));
    m.halt("test fault");
    assert!(matches!(m.state(), State::Faulted(_)));
    assert!(matches!(m.home(&[]), Err(MachineError::Faulted(_))));
    assert!(matches!(m.state(), State::Faulted(_)));
    drop(m);
    sim.stop();
}

/// How a homing started with released motors is stopped part way.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Stop {
    Halt,
    /// An abort under [`Machine::hold_abort`], as the daemon raises it.
    AbortHeld,
    /// A bare [`Machine::abort`], as a library caller may raise it.
    AbortBare,
}

/// Home from Configured on a virtual-time thread and stop it `t_ms` in.
/// Returns the call's result, the state after and the homed flags.
fn home_released_stopped(stop: Stop, t_ms: u64) -> (bool, State, [bool; 3]) {
    let cfg = config_text(&format!("g28-released-{stop:?}-{t_ms}"), &ender_z_switch());
    let (m, sim) = bring_up(&cfg, &sim_opts([100.0, 100.0, 50.0]));
    m.disable().unwrap();
    let hold = (stop == Stop::AbortHeld).then(|| m.hold_abort());
    let mut moved = false;
    let r = std::thread::scope(|s| {
        let h = m
            .clock()
            .spawn_scoped(s, "home", || m.home_moved(&[], &mut moved))
            .unwrap();
        m.clock().sleep(Duration::from_millis(t_ms));
        match stop {
            Stop::Halt => m.halt("test halt"),
            Stop::AbortHeld | Stop::AbortBare => m.abort(),
        }
        h.join().unwrap()
    });
    drop(hold);
    let out = (r.is_ok(), m.state(), m.homed());
    let _ = m.shutdown();
    drop(m);
    sim.stop();
    out
}

/// A halt or an abort at any instant of a homing started with released
/// motors ends it: in the enable, at the enable's end (where a bare abort
/// was once cleared by the homing's start) and in the homing. The
/// enable ends at about 250 ms with the simulator's settle time.
#[test]
fn a_stop_during_the_enable_of_a_homing_ends_it() {
    let instants = (0..1000).step_by(250).chain((239..272).step_by(3));
    for t in instants {
        for stop in [Stop::Halt, Stop::AbortHeld, Stop::AbortBare] {
            let (ok, state, homed) = home_released_stopped(stop, t);
            assert!(!ok, "{stop:?} at {t} ms: the homing completed");
            assert!(
                matches!(state, State::Faulted(_)),
                "{stop:?} at {t} ms: {state}"
            );
            assert_eq!(homed, [false; 3], "{stop:?} at {t} ms");
        }
    }
}

/// The enable succeeds and the homing is then refused before anything
/// moved: Ready, motors on, every axis unhomed.
#[test]
fn a_homing_refused_after_the_enable_leaves_the_motors_on() {
    // The eddy probe fixture: Z homes at an xy-position, X and Y first.
    let cfg = config("ender3-skr-mini-test-fixture.kdl");
    let (m, sim) = bring_up(&cfg, &sim_opts([100.0, 100.0, 5.0]));
    m.disable().unwrap();
    assert_eq!(m.state(), State::Configured);
    let mut moved = true;
    let e = m.home_moved(&[Axis::Z], &mut moved).unwrap_err();
    assert!(e.to_string().contains("home X and Y first"), "{e}");
    assert!(!moved);
    assert_eq!(m.state(), State::Ready);
    assert_eq!(m.homed(), [false; 3]);
    drop(m);
    sim.stop();
}
