// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The StallGuard tuning helper (`Machine::stall_tune`, G-code
//! `STALLGUARD_TUNE`) on the simulator, in virtual time: SG_RESULT read
//! during a move at the homing speed on the SKR's shared UART (Ender 3 with
//! X sensorless), the drivers set up as for homing and restored on every
//! exit (end of travel, stall, abort, device fault, read error); and on
//! the Trident (Manta M8P V2.0, CoreXY), whose TMC2209 modules are on
//! socket lines: X and Y sampled over the socket line during the move, the
//! unhomed DISTANCE rule, restores, and the refusal of an axis with a
//! motor on another device than the DIAG.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common;
use common::*;
use kiseki_config::Axis;
use kiseki_machine::*;
use std::time::Duration;

const GCONF: u8 = 0x00;
const SPREAD: u32 = 1 << 2;
const IHOLD_IRUN: u8 = 0x10;
/// Motor index of stepper-x on the SKR Mini E3 V3.0.
const X: usize = 0;

/// The Ender 3 example with X homed sensorless: `spread` prints X in
/// SpreadCycle (switched to StealthChop for the homing), `current` sets a
/// homing current of 0.4 A.
fn ender(test: &str, spread: bool, current: bool) -> kiseki_config::PrinterConfig {
    let mut t = ender_z_switch()
        .replace("jumper \"X-DIAG\" off", "jumper \"X-DIAG\" on")
        .replacen(
            "endstop \"main:X-STOP\" trigger=\"high\"",
            if current {
                "endstop stall=\"stepper-x\" threshold=60 current=0.4"
            } else {
                "endstop stall=\"stepper-x\" threshold=60"
            },
            1,
        )
        .replacen("        second-speed 5\n", "", 1);
    if spread {
        t = t.replacen(
            "    run-current 0.58        // VERIFY: A RMS, below the motor's rating\n",
            "    run-current 0.58\n    driver-mode \"spreadcycle\"\n",
            1,
        );
    }
    let cfg = config_text(test, &t);
    let x = cfg
        .steppers
        .iter()
        .position(|s| s.name == "stepper-x")
        .unwrap();
    assert_eq!(usize::from(cfg.steppers[x].motor.index), X);
    cfg
}

fn irun_writes(sim: &kiseki_machine::sim::SimPrinter, motor: usize) -> Vec<u8> {
    let t = sim.device(0).tmc();
    let t = t.lock().unwrap();
    t.chips[motor]
        .writes
        .iter()
        .filter(|w| w.0 == IHOLD_IRUN)
        .map(|w| ((w.1 >> 8) & 0x1F) as u8)
        .collect()
}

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

/// IRUN of `amps` on the SKR's 0.11 Ohm sense resistors.
fn cs(amps: f64) -> u8 {
    kiseki_host::tmc2209::current_setting(amps, 0.11)
        .unwrap()
        .cs
}

/// The simulated free-running SG_RESULT at the X homing speed (50 mm/s on
/// 40 mm per turn, 200 full steps: 250 full steps/s) and IRUN `irun`.
fn sg_at_homing_speed(irun: u8) -> u16 {
    kiseki_sim::tmc::sg_free(250.0, u32::from(irun)) as u16
}

/// Every sample of `r` within 15 % of `want` and their mean within 3 %:
/// the simulator estimates TSTEP from the step count over 2 ms windows of
/// burst steps, which jitters by about 10 %, so the readings spread around
/// the model's value (a min below the max, as on a real motor).
#[track_caller]
fn assert_near(r: &StallTuneReport, want: u16) {
    let w = f64::from(want);
    assert!(!r.samples.is_empty(), "{r:?}");
    assert!(
        r.samples
            .iter()
            .all(|&v| (f64::from(v) - w).abs() <= 0.15 * w),
        "every sample at speed near {want}: {:?}",
        r.samples
    );
    let mean = r.mean().unwrap();
    assert!((mean - w).abs() <= 0.03 * w, "mean {mean}, want {want}");
}

/// Run `stall_tune` on a thread and do `act` after `after` of virtual time.
fn tune_and<R: Send>(
    m: &Machine,
    distance: Option<f64>,
    after: Duration,
    act: impl FnOnce() -> R,
) -> (Result<StallTuneReport, MachineError>, R) {
    std::thread::scope(|s| {
        let h = m
            .clock()
            .spawn_scoped(s, "tune", || m.stall_tune(Axis::X, distance))
            .unwrap();
        m.clock().sleep(after);
        let r = act();
        (h.join().unwrap(), r)
    })
}

/// SpreadCycle X with a homing current: the move runs in StealthChop at
/// 0.4 A (SG_RESULT is the model's value for IRUN of 0.4 A, not of the run
/// current), every sample at speed, the suggestion a quarter of the lowest
/// reading; afterwards SpreadCycle and the run current are back, the motor
/// enabled, the axis unhomed, the machine Ready.
#[test]
fn shared_uart_tune_samples_at_speed_and_restores_the_drivers() {
    let cfg = ender("tune-spread", true, true);
    let (m, sim) = bring_up(&cfg, &sim_opts([100.0, 100.0, 50.0]));
    m.home(&[Axis::X]).unwrap();
    assert!(m.homed()[0]);
    let x0 = sim.toolhead()[0];
    let before = (irun_writes(&sim, X).len(), gconf_writes(&sim, X).len());
    let r = m.stall_tune(Axis::X, None).unwrap();
    // Default: half the axis (235 mm) away from the homing end (min).
    assert!((r.distance - 117.5).abs() < 1e-9, "{r:?}");
    assert!((r.moved - 117.5).abs() < 0.01, "{r:?}");
    assert!((sim.toolhead()[0] - (x0 + 117.5)).abs() < 0.05);
    assert!(!r.stalled);
    assert_eq!(r.stepper, "stepper-x");
    assert_eq!(r.threshold, 60);
    // 117.5 mm at 50 mm/s cruise is about 2.3 s: one sample every 10 ms.
    assert!(r.samples.len() > 150, "{} samples", r.samples.len());
    let want = sg_at_homing_speed(cs(0.4));
    assert_near(&r, want);
    assert!(r.below_speed > 0, "acceleration reads left out");
    let lo = r.min().unwrap();
    assert_eq!(r.suggested(), Some((lo / 4) as u8));
    assert_eq!(r.limit(), Some(((lo - 1) / 2) as u8));
    // The homing current's reading is not the run current's.
    assert!(want.abs_diff(sg_at_homing_speed(cs(0.58))) > 20);
    // Set up and restored exactly as for homing: StealthChop + 0.4 A, then
    // SpreadCycle + run current.
    let g = gconf_writes(&sim, X);
    assert_eq!(g.len(), before.1 + 2, "{g:x?}");
    assert!(g[g.len() - 2] & SPREAD == 0 && g[g.len() - 1] & SPREAD != 0);
    let i = irun_writes(&sim, X);
    assert_eq!(&i[before.0..], [cs(0.4), cs(0.58)]);
    assert!(sim.device(0).outputs().enabled[X]);
    assert_eq!(sim.device(0).outputs().releases[X], 0, "never released");
    assert!(!m.homed()[0], "the axis is unhomed after the helper");
    assert_eq!(m.state(), State::Ready);
    drop(m);
    sim.stop();
}

/// StealthChop X without a homing current: nothing is switched or written,
/// SG_RESULT reads the run current's value.
#[test]
fn stealthchop_without_homing_current_writes_nothing() {
    let cfg = ender("tune-stealth", false, false);
    let (m, sim) = bring_up(&cfg, &sim_opts([100.0, 100.0, 50.0]));
    let writes = sim.device(0).tmc().lock().unwrap().chips[X].writes.len();
    let r = m.stall_tune(Axis::X, Some(-60.0)).unwrap();
    assert!((r.moved + 60.0).abs() < 0.01, "{r:?}");
    assert_near(&r, sg_at_homing_speed(cs(0.58)));
    assert_eq!(
        sim.device(0).tmc().lock().unwrap().chips[X].writes.len(),
        writes,
        "no register written"
    );
    assert_eq!(m.state(), State::Ready);
    drop(m);
    sim.stop();
}

/// The move runs into the X end: DIAG stops it there (the homing move's
/// protection), the report says so and gives no suggestion; drivers back.
#[test]
fn a_stall_at_the_end_stops_the_move_and_gives_no_suggestion() {
    let cfg = ender("tune-stall", true, true);
    let (m, sim) = bring_up(&cfg, &sim_opts([60.0, 100.0, 50.0]));
    let r = m.stall_tune(Axis::X, Some(-100.0)).unwrap();
    assert!(r.stalled, "{r:?}");
    // Stopped at the end (homing position 0), not 100 mm further.
    let x = sim.toolhead()[0];
    assert!(x > -0.5 && x < 0.5, "stopped at the end: {x}");
    assert!((r.moved + 60.0).abs() < 0.5, "{r:?}");
    assert_eq!((r.suggested(), r.limit()), (None, None));
    let g = gconf_writes(&sim, X);
    assert!(g.last().unwrap() & SPREAD != 0, "{g:x?}");
    assert_eq!(irun_writes(&sim, X).last(), Some(&cs(0.58)));
    assert!(sim.device(0).outputs().enabled[X]);
    assert!(!m.homed()[0]);
    assert_eq!(m.state(), State::Ready);
    drop(m);
    sim.stop();
}

/// Abort mid-move: Faulted (abort is a fault, as for homing), the drivers
/// restored to SpreadCycle and the run current, the motor never released
/// by the helper (ksk-k5sd).
#[test]
fn abort_mid_move_restores_the_drivers() {
    let cfg = ender("tune-abort", true, true);
    let (m, sim) = bring_up(&cfg, &sim_opts([20.0, 100.0, 50.0]));
    let (r, at) = tune_and(&m, Some(200.0), Duration::from_millis(1500), || {
        let at = sim.toolhead()[0];
        m.abort();
        at
    });
    let e = r.unwrap_err();
    assert!(matches!(e, MachineError::Faulted(_)), "{e:?}");
    assert!(at > 25.0 && at < 215.0, "aborted mid-move at {at}");
    assert!(matches!(m.state(), State::Faulted(_)));
    let g = gconf_writes(&sim, X);
    assert!(g.last().unwrap() & SPREAD != 0, "{g:x?}");
    assert_eq!(irun_writes(&sim, X).last(), Some(&cs(0.58)));
    assert_eq!(sim.device(0).outputs().releases[X], 0, "never released");
    // Restores succeeded: recovery does not demand a new driver setup.
    assert_ne!(m.recover().unwrap(), State::Connected);
    drop(m);
    sim.stop();
}

/// A device fault mid-move (a thermistor opens): Faulted, drivers restored.
#[test]
fn a_device_fault_mid_move_restores_the_drivers() {
    let cfg = ender("tune-fault", true, true);
    let (m, sim) = bring_up(&cfg, &sim_opts([20.0, 100.0, 50.0]));
    let (r, ()) = tune_and(&m, Some(200.0), Duration::from_millis(1500), || {
        sim.device(0).thermal().lock().unwrap().channel_fault[0] =
            Some(kiseki_sim::ChannelFault::Open);
    });
    let e = r.unwrap_err();
    assert!(matches!(e, MachineError::Faulted(_)), "{e:?}");
    assert!(matches!(m.state(), State::Faulted(_)));
    let g = gconf_writes(&sim, X);
    assert!(g.last().unwrap() & SPREAD != 0, "{g:x?}");
    assert_eq!(irun_writes(&sim, X).last(), Some(&cs(0.58)));
    assert_eq!(sim.device(0).outputs().releases[X], 0, "never released");
    drop(m);
    sim.stop();
}

/// SG_RESULT reads fail mid-move (bad CRC on the driver's replies for a
/// while): the move ends normally, the drivers are restored once the bus
/// is clean again, and the helper reports the read error (no summary); the
/// machine stays Ready.
#[test]
fn a_read_error_mid_move_is_reported_after_the_restore() {
    let cfg = ender("tune-read", true, true);
    let (m, sim) = bring_up(&cfg, &sim_opts([20.0, 100.0, 50.0]));
    let (r, ()) = tune_and(&m, Some(200.0), Duration::from_millis(1500), || {
        sim.device(0).tmc().lock().unwrap().chips[X].fault = kiseki_sim::TmcFault::BadCrc;
        m.clock().sleep(Duration::from_millis(100));
        sim.device(0).tmc().lock().unwrap().chips[X].fault = kiseki_sim::TmcFault::None;
    });
    let e = r.unwrap_err();
    let t = e.to_string();
    assert!(
        t.contains("reading SG_RESULT of stepper `stepper-x` failed"),
        "{t}"
    );
    assert!(
        (sim.toolhead()[0] - 220.0).abs() < 0.05,
        "the move ran to its end"
    );
    let g = gconf_writes(&sim, X);
    assert!(g.last().unwrap() & SPREAD != 0, "{g:x?}");
    assert_eq!(irun_writes(&sim, X).last(), Some(&cs(0.58)));
    assert!(sim.device(0).outputs().enabled[X]);
    assert_eq!(m.state(), State::Ready);
    drop(m);
    sim.stop();
}

/// Refusals before anything moves or is written: an axis without
/// sensorless homing, a distance over the axis length or out of the limits
/// of a homed axis, a move too short to reach the homing speed.
#[test]
fn refusals_move_and_write_nothing() {
    let cfg = ender("tune-refuse", true, true);
    let (m, sim) = bring_up(&cfg, &sim_opts([100.0, 100.0, 50.0]));
    m.home(&[Axis::X]).unwrap();
    let steps = sim.motor_steps();
    let writes = sim.device(0).tmc().lock().unwrap().chips[X].writes.len();
    for (axis, d, want) in [
        (Axis::Y, None, "no sensorless homing"),
        (Axis::X, Some(300.0), "at most the axis length"),
        (Axis::X, Some(-50.0), "leaves the axis limits"),
        (Axis::X, Some(6.0), "too short to reach the homing speed"),
    ] {
        let e = m.stall_tune(axis, d).unwrap_err();
        assert!(matches!(e, MachineError::Refused(_)), "{e:?}");
        assert!(e.to_string().contains(want), "{e}");
    }
    assert_eq!(sim.motor_steps(), steps, "nothing moved");
    assert_eq!(
        sim.device(0).tmc().lock().unwrap().chips[X].writes.len(),
        writes
    );
    assert!(m.homed()[0], "a refusal keeps the axis homed");
    assert_eq!(m.state(), State::Ready);
    drop(m);
    sim.stop();
}

/// DIAG goes active between the standstill check and the arming (forced
/// high once the setup writes the first driver register, after the
/// check): the device refuses to start, nothing moves, the drivers are
/// restored, and the refusal keeps the axis homed (so the G-code layer
/// keeps its G92 offset).
#[test]
fn diag_active_at_arm_time_is_refused_and_keeps_the_axis_homed() {
    let cfg = ender("tune-armed", true, true);
    let (m, sim) = bring_up(&cfg, &sim_opts([100.0, 100.0, 50.0]));
    m.home(&[Axis::X]).unwrap();
    assert!(m.homed()[0]);
    let steps = sim.motor_steps();
    let tmc = sim.device(0).tmc();
    let n0 = tmc.lock().unwrap().chips[X].writes.len();
    let input = usize::from(cfg.axis(Axis::X).endstop.as_ref().unwrap().index);
    sim.device(0).set_input(
        input,
        kiseki_sim::InputSource::Custom(kiseki_sim::InputFn(std::sync::Arc::new(move || {
            tmc.lock().unwrap().chips[X].writes.len() > n0
        }))),
    );
    let e = m.stall_tune(Axis::X, Some(60.0)).unwrap_err();
    assert!(matches!(e, MachineError::Refused(_)), "{e:?}");
    assert!(
        e.to_string().contains("was active when the stop was armed"),
        "{e:?}"
    );
    assert_eq!(sim.motor_steps(), steps, "nothing moved");
    assert!(m.homed()[0], "a refusal keeps the axis homed");
    let g = gconf_writes(&sim, X);
    assert!(g.last().unwrap() & SPREAD != 0, "restored: {g:x?}");
    assert_eq!(irun_writes(&sim, X).last(), Some(&cs(0.58)));
    assert_eq!(m.state(), State::Ready);
    drop(m);
    sim.stop();
}

/// A clock model too poor after the retries: a refusal that names the
/// limit, keeps the axis homed and leaves the drivers restored.
#[test]
fn a_poor_clock_is_a_refusal_naming_the_limit() {
    let mut cfg = ender("tune-clock", true, true);
    cfg.devices[0].max_clock_uncertainty_us = 100;
    let (m, sim) = bring_up(&cfg, &sim_opts([100.0, 100.0, 50.0]));
    m.home(&[Axis::X]).unwrap();
    let (jh, ju) = sim.jitter(0).unwrap();
    jh.set(Duration::from_micros(400));
    ju.set(Duration::from_micros(400));
    sim.clock().sleep(Duration::from_secs(10));
    let steps = sim.motor_steps();
    let e = m.stall_tune(Axis::X, Some(60.0)).unwrap_err();
    assert!(matches!(e, MachineError::Refused(_)), "{e:?}");
    let t = e.to_string();
    assert!(t.contains("too poor") && t.contains("limit"), "{t}");
    assert_eq!(sim.motor_steps(), steps, "nothing moved");
    assert!(m.homed()[0], "a refusal keeps the axis homed");
    let g = gconf_writes(&sim, X);
    assert!(g.last().unwrap() & SPREAD != 0, "restored: {g:x?}");
    assert_eq!(m.state(), State::Ready);
    drop(m);
    sim.stop();
}

/// An unhomed X without DISTANCE: refused before anything moves or is
/// written, telling the user to place the carriage and pass a DISTANCE;
/// with one the refusal does not apply, and once X is homed the default
/// (half the axis) runs (`shared_uart_tune_samples_at_speed_...`).
#[test]
fn unhomed_x_needs_an_explicit_distance() {
    let cfg = ender("tune-unhomed", true, true);
    let (m, sim) = bring_up(&cfg, &sim_opts([100.0, 100.0, 50.0]));
    assert!(!m.homed()[0]);
    let steps = sim.motor_steps();
    let writes = sim.device(0).tmc().lock().unwrap().chips[X].writes.len();
    let e = m.stall_tune(Axis::X, None).unwrap_err();
    assert!(matches!(e, MachineError::Refused(_)), "{e:?}");
    let t = e.to_string();
    assert!(
        t.contains("X is not homed") && t.contains("by hand") && t.contains("DISTANCE"),
        "{t}"
    );
    assert_eq!(sim.motor_steps(), steps, "nothing moved");
    assert_eq!(
        sim.device(0).tmc().lock().unwrap().chips[X].writes.len(),
        writes,
        "no register written"
    );
    assert_eq!(m.state(), State::Ready);
    // An explicit DISTANCE passes this check (here refused later, as too
    // short for the homing speed: the point is the reason changes).
    let e = m.stall_tune(Axis::X, Some(-1.0)).unwrap_err();
    assert!(!e.to_string().contains("not homed"), "{e}");
    // Homed, then released (M84): unhomed again, the bare command refused.
    m.home(&[Axis::X]).unwrap();
    m.disable().unwrap();
    m.enable().unwrap();
    assert!(!m.homed()[0]);
    let e = m.stall_tune(Axis::X, None).unwrap_err();
    assert!(e.to_string().contains("X is not homed"), "{e}");
    drop(m);
    sim.stop();
}

/// Z sensorless homing to max (the bed-side end is min): an unhomed Z
/// needs an explicit DISTANCE like every unhomed axis (the default would
/// go toward the bed); with one the refusal does not apply.
#[test]
fn unhomed_z_homing_to_max_needs_an_explicit_distance() {
    let t = ender_z_switch()
        .replace("jumper \"Z-DIAG\" off", "jumper \"Z-DIAG\" on")
        .replace(
            "endstop \"main:Z-STOP\" trigger=\"high\"",
            "endstop stall=\"stepper-z\" threshold=60",
        );
    let i = t.find("axis \"z\"").unwrap();
    let (head, z) = t.split_at(i);
    let z = z
        .replacen("direction \"min\"", "direction \"max\"", 1)
        .replacen("        second-speed 1\n", "", 1)
        .replacen("speed 5 ", "speed 8 ", 1)
        .replacen("max-velocity 5", "max-velocity 10", 1);
    let cfg = config_text("tune-zmax", &format!("{head}{z}"));
    let (m, sim) = bring_up(&cfg, &sim_opts([100.0, 100.0, 50.0]));
    let steps = sim.motor_steps();
    assert!(!m.homed()[2]);
    let e = m.stall_tune(Axis::Z, None).unwrap_err();
    assert!(matches!(e, MachineError::Refused(_)), "{e:?}");
    let t = e.to_string();
    assert!(
        t.contains("Z is not homed") && t.contains("DISTANCE"),
        "{t}"
    );
    assert_eq!(sim.motor_steps(), steps, "nothing moved");
    // An explicit DISTANCE passes this check (here refused later, as too
    // short for the Z homing speed: the point is the reason changes).
    let e = m.stall_tune(Axis::Z, Some(-1.0)).unwrap_err();
    assert!(!e.to_string().contains("not homed"), "{e}");
    drop(m);
    sim.stop();
}

/// A slow driver bus (60 ms round trip): every TSTEP read is over the
/// 50 ms limit, so no SG_RESULT read follows it (one sampler pass stays
/// bounded), the readings are counted as skipped, the move runs to its end
/// and the report gives no suggestion.
#[test]
fn a_slow_bus_skips_the_sg_result_reads() {
    let cfg = ender("tune-slow", true, true);
    let so = kiseki_machine::sim::SimOptions {
        delay: vec![Duration::from_millis(30), Duration::from_micros(800)],
        ..sim_opts([20.0, 100.0, 50.0])
    };
    let (m, sim) = bring_up(&cfg, &so);
    let r = m.stall_tune(Axis::X, Some(150.0)).unwrap();
    assert!(r.samples.is_empty(), "{r:?}");
    assert!(r.slow_reads > 10, "{r:?}");
    assert_eq!(r.suggested(), None);
    assert!((r.moved - 150.0).abs() < 0.01, "{r:?}");
    assert_eq!(m.state(), State::Ready);
    drop(m);
    sim.stop();
}

/// The Trident (Manta M8P V2.0, CoreXY): every TMC2209 is a module on its
/// socket's own line.
fn trident() -> kiseki_config::PrinterConfig {
    config("trident-manta-ebb36.kdl")
}

/// Motor index on the Manta of Trident stepper `name` (belt-b on M1 = 0,
/// belt-a on M2 = 1).
fn motor_of(cfg: &kiseki_config::PrinterConfig, name: &str) -> usize {
    let s = cfg.steppers.iter().find(|s| s.name == name).unwrap();
    assert_eq!(s.motor.device, 0, "{name} on the Manta");
    assert!(
        s.driver.as_ref().unwrap().socket.is_some(),
        "{name} is a socket module"
    );
    usize::from(s.motor.index)
}

/// The Trident's free-running SG_RESULT at its X/Y homing speed (40 mm/s
/// on 40 mm pulleys, 200 full steps: 200 full steps/s per belt motor; a
/// CoreXY motor turns at the axis speed for a single-axis move) and the
/// homing current 0.4 A.
fn trident_sg() -> u16 {
    kiseki_sim::tmc::sg_free(200.0, u32::from(cs(0.4))) as u16
}

/// Run `stall_tune(axis, distance)` on a thread and do `act` after `after`.
fn tune_axis_and<R: Send>(
    m: &Machine,
    axis: Axis,
    distance: Option<f64>,
    after: Duration,
    act: impl FnOnce() -> R,
) -> (Result<StallTuneReport, MachineError>, R) {
    std::thread::scope(|s| {
        let h = m
            .clock()
            .spawn_scoped(s, "tune", || m.stall_tune(axis, distance))
            .unwrap();
        m.clock().sleep(after);
        let r = act();
        (h.join().unwrap(), r)
    })
}

/// X on the Trident, homed: both belt motors turn (CoreXY), the head
/// moves along X only, the DIAG stepper `belt-b` (socket M1) is sampled
/// during the move over its socket line with the stop armed, gated on its
/// own motor speed; set up as for homing (belt-b to StealthChop, both belt
/// motors at 0.4 A) and restored (SpreadCycle, 0.85 A), motors enabled,
/// X unhomed and Y still homed.
#[test]
fn trident_x_samples_belt_b_over_its_socket_line_during_the_move() {
    let cfg = trident();
    let (b, a) = (motor_of(&cfg, "belt-b"), motor_of(&cfg, "belt-a"));
    let (m, sim) = bring_up(&cfg, &sim_opts([150.0, 150.0, 100.0]));
    m.home(&[Axis::X, Axis::Y]).unwrap();
    let th0 = sim.toolhead();
    assert!((th0[0] - retracted(&cfg, Axis::X)).abs() < 0.05, "{th0:?}");
    assert!((th0[1] - retracted(&cfg, Axis::Y)).abs() < 0.05, "{th0:?}");
    {
        let t = sim.device(0).tmc();
        let t = t.lock().unwrap();
        assert_eq!(t.chips[b].bus, kiseki_sim::socket_bus(b as u8));
        assert_eq!(t.chips[a].bus, kiseki_sim::socket_bus(a as u8));
    }
    let g0 = (gconf_writes(&sim, b).len(), gconf_writes(&sim, a).len());
    let i0 = (irun_writes(&sim, b).len(), irun_writes(&sim, a).len());
    let steps0 = sim.motor_steps();
    let r = m.stall_tune(Axis::X, None).unwrap();
    // Default: half the axis (300 mm) away from the homing end.
    let away = -homing_sign(&cfg, Axis::X) * 150.0;
    assert!((r.distance - away).abs() < 1e-9, "{r:?}");
    assert!((r.moved - away).abs() < 0.01, "{r:?}");
    let th = sim.toolhead();
    assert!((th[0] - (th0[0] + away)).abs() < 0.05, "{th:?}");
    assert!((th[1] - th0[1]).abs() < 0.05, "Y untouched: {th:?}");
    let steps = sim.motor_steps();
    // A pure X move on CoreXY turns both belt motors by the same amount
    // (and nothing else).
    let turned: Vec<u64> = steps
        .iter()
        .zip(&steps0)
        .map(|(s, s0)| s.abs_diff(*s0))
        .filter(|&d| d > 0)
        .collect();
    assert_eq!(turned.len(), 2, "{steps0:?} -> {steps:?}");
    assert!(
        turned[0] > 1000 && turned[0].abs_diff(turned[1]) <= 2,
        "{turned:?}"
    );
    assert_eq!(r.stepper, "belt-b");
    assert!(!r.stalled);
    // 150 mm at 40 mm/s: about 3.5 s at speed, one sample every 10 ms.
    assert!(r.samples.len() > 250, "{} samples", r.samples.len());
    assert!(r.below_speed > 0, "acceleration reads left out");
    assert_eq!(r.slow_reads, 0);
    assert_near(&r, trident_sg());
    // Set up and restored as for X homing: belt-b StealthChop and back,
    // belt-a stays in SpreadCycle; both at 0.4 A and back to 0.85 A.
    let g = gconf_writes(&sim, b);
    assert_eq!(g.len(), g0.0 + 2, "{g:x?}");
    assert!(g[g.len() - 2] & SPREAD == 0 && g[g.len() - 1] & SPREAD != 0);
    // belt-a is set up again at the homing current (GCONF rewritten),
    // always in SpreadCycle.
    let ga = gconf_writes(&sim, a);
    assert!(ga[g0.1..].iter().all(|v| v & SPREAD != 0), "{ga:x?}");
    assert_eq!(&irun_writes(&sim, b)[i0.0..], [cs(0.4), cs(0.85)]);
    assert_eq!(&irun_writes(&sim, a)[i0.1..], [cs(0.4), cs(0.85)]);
    let out = sim.device(0).outputs();
    assert!(out.enabled[a] && out.enabled[b]);
    assert!(r.also_unhomed.is_empty(), "{r:?}");
    assert_eq!(m.homed(), [false, true, false]);
    assert_eq!(m.state(), State::Ready);
    drop(m);
    sim.stop();
}

/// Y on the Trident, unhomed: refused without DISTANCE (nothing moves or
/// is written); with a short explicit DISTANCE the DIAG stepper `belt-a`
/// (socket M2) is sampled, X stays where it was, belt-a is switched and
/// restored, belt-b keeps its chopper.
#[test]
fn trident_unhomed_y_needs_a_distance_and_samples_belt_a() {
    let cfg = trident();
    let (b, a) = (motor_of(&cfg, "belt-b"), motor_of(&cfg, "belt-a"));
    let (m, sim) = bring_up(&cfg, &sim_opts([150.0, 150.0, 100.0]));
    assert_eq!(m.homed(), [false, false, false]);
    let steps = sim.motor_steps();
    let writes = sim.device(0).tmc().lock().unwrap().transactions;
    let e = m.stall_tune(Axis::Y, None).unwrap_err();
    assert!(matches!(e, MachineError::Refused(_)), "{e:?}");
    let t = e.to_string();
    assert!(
        t.contains("Y is not homed") && t.contains("DISTANCE"),
        "{t}"
    );
    assert_eq!(sim.motor_steps(), steps, "nothing moved");
    let after = sim.device(0).tmc().lock().unwrap().transactions;
    assert_eq!(after, writes, "no driver transaction");
    let g0 = (gconf_writes(&sim, b).len(), gconf_writes(&sim, a).len());
    let r = m.stall_tune(Axis::Y, Some(-100.0)).unwrap();
    assert_eq!(r.stepper, "belt-a");
    assert!((r.moved + 100.0).abs() < 0.01, "{r:?}");
    let th = sim.toolhead();
    assert!(
        (th[1] - 50.0).abs() < 0.05 && (th[0] - 150.0).abs() < 0.05,
        "{th:?}"
    );
    assert!(r.samples.len() > 150, "{} samples", r.samples.len());
    assert_near(&r, trident_sg());
    let g = gconf_writes(&sim, a);
    assert_eq!(g.len(), g0.1 + 2, "{g:x?}");
    assert!(g[g.len() - 2] & SPREAD == 0 && g[g.len() - 1] & SPREAD != 0);
    let gb = gconf_writes(&sim, b);
    assert!(gb[g0.0..].iter().all(|v| v & SPREAD != 0), "{gb:x?}");
    for i in [a, b] {
        assert_eq!(irun_writes(&sim, i).last(), Some(&cs(0.85)), "motor {i}");
    }
    assert_eq!(m.homed(), [false, false, false]);
    assert_eq!(m.state(), State::Ready);
    drop(m);
    sim.stop();
}

/// The Trident's X runs into its homing end: DIAG on the socket module
/// stops both belt motors there, the report says stalled, both belt
/// drivers back (belt-b SpreadCycle, both at the run current). Y was homed:
/// the belt motors ran into the end until the stop and also drive Y, so Y
/// is unhomed too (the report names it). A move that ends at its planned
/// end keeps Y homed (`trident_x_samples_belt_b_...`).
#[test]
fn trident_a_stall_at_the_end_stops_both_belt_motors() {
    let cfg = trident();
    let (b, a) = (motor_of(&cfg, "belt-b"), motor_of(&cfg, "belt-a"));
    let (m, sim) = bring_up(&cfg, &sim_opts([150.0, 150.0, 100.0]));
    m.home(&[Axis::Y]).unwrap();
    assert_eq!(m.homed(), [false, true, false]);
    let y0 = sim.toolhead()[1];
    let toward = homing_sign(&cfg, Axis::X) * 250.0;
    let r = m.stall_tune(Axis::X, Some(toward)).unwrap();
    assert!(r.stalled, "{r:?}");
    let th = sim.toolhead();
    let end = cfg.axis(Axis::X).homing.as_ref().unwrap().position;
    assert!((th[0] - end).abs() < 0.5, "stopped at the end: {th:?}");
    assert!((th[1] - y0).abs() < 0.05, "both motors stopped: {th:?}");
    assert_eq!((r.suggested(), r.limit()), (None, None));
    let g = gconf_writes(&sim, b);
    assert!(g.last().unwrap() & SPREAD != 0, "{g:x?}");
    for i in [a, b] {
        assert_eq!(irun_writes(&sim, i).last(), Some(&cs(0.85)), "motor {i}");
    }
    assert_eq!(r.also_unhomed, vec![Axis::Y]);
    assert_eq!(m.homed(), [false, false, false], "Y unhomed by the stall");
    assert_eq!(m.state(), State::Ready);
    drop(m);
    sim.stop();
}

/// A device fault mid-move on the Trident (a thermistor opens): Faulted,
/// both belt drivers restored over their socket lines, never released.
#[test]
fn trident_a_device_fault_mid_move_restores_both_belt_drivers() {
    let cfg = trident();
    let (b, a) = (motor_of(&cfg, "belt-b"), motor_of(&cfg, "belt-a"));
    let (m, sim) = bring_up(&cfg, &sim_opts([20.0, 150.0, 100.0]));
    let (r, ()) = tune_axis_and(
        &m,
        Axis::X,
        Some(250.0),
        Duration::from_millis(1500),
        || {
            sim.device(0).thermal().lock().unwrap().channel_fault[0] =
                Some(kiseki_sim::ChannelFault::Open);
        },
    );
    let e = r.unwrap_err();
    assert!(matches!(e, MachineError::Faulted(_)), "{e:?}");
    assert!(matches!(m.state(), State::Faulted(_)));
    let g = gconf_writes(&sim, b);
    assert!(g.last().unwrap() & SPREAD != 0, "{g:x?}");
    let out = sim.device(0).outputs();
    for i in [a, b] {
        assert_eq!(irun_writes(&sim, i).last(), Some(&cs(0.85)), "motor {i}");
        assert_eq!(out.releases[i], 0, "motor {i} never released");
    }
    drop(m);
    sim.stop();
}

/// A slow bus on the Trident (60 ms round trip to the Manta): every TSTEP
/// read over its socket line is over the 50 ms limit, so no SG_RESULT read
/// follows it; the readings are counted as skipped, the move runs to its
/// end, no suggestion.
#[test]
fn trident_a_slow_bus_skips_the_sg_result_reads() {
    let cfg = trident();
    let so = kiseki_machine::sim::SimOptions {
        delay: vec![Duration::from_millis(30), Duration::from_micros(800)],
        ..sim_opts([20.0, 150.0, 100.0])
    };
    let (m, sim) = bring_up(&cfg, &so);
    let r = m.stall_tune(Axis::X, Some(200.0)).unwrap();
    assert_eq!(r.stepper, "belt-b");
    assert!(r.samples.is_empty(), "{r:?}");
    assert!(r.slow_reads > 10, "{r:?}");
    assert_eq!(r.suggested(), None);
    assert!((r.moved - 200.0).abs() < 0.01, "{r:?}");
    assert_eq!(m.state(), State::Ready);
    drop(m);
    sim.stop();
}

/// Abort mid-move on the Trident: Faulted, both belt drivers restored over
/// their socket lines (SpreadCycle, run current), never released.
#[test]
fn trident_abort_mid_move_restores_both_belt_drivers() {
    let cfg = trident();
    let (b, a) = (motor_of(&cfg, "belt-b"), motor_of(&cfg, "belt-a"));
    let (m, sim) = bring_up(&cfg, &sim_opts([20.0, 150.0, 100.0]));
    let (r, ()) = tune_axis_and(
        &m,
        Axis::X,
        Some(250.0),
        Duration::from_millis(1500),
        || m.abort(),
    );
    let e = r.unwrap_err();
    assert!(matches!(e, MachineError::Faulted(_)), "{e:?}");
    assert!(matches!(m.state(), State::Faulted(_)));
    let g = gconf_writes(&sim, b);
    assert!(g.last().unwrap() & SPREAD != 0, "{g:x?}");
    let out = sim.device(0).outputs();
    for i in [a, b] {
        assert_eq!(irun_writes(&sim, i).last(), Some(&cs(0.85)), "motor {i}");
        assert_eq!(out.releases[i], 0, "motor {i} never released");
    }
    assert_ne!(m.recover().unwrap(), State::Connected);
    drop(m);
    sim.stop();
}

/// Socket-line reads fail mid-move (bad CRC for a while): the move runs to
/// its end, the drivers are restored once the line is clean, the helper
/// reports the read error, the machine stays Ready.
#[test]
fn trident_a_socket_read_error_mid_move_is_reported_after_the_restore() {
    let cfg = trident();
    let (b, a) = (motor_of(&cfg, "belt-b"), motor_of(&cfg, "belt-a"));
    let (m, sim) = bring_up(&cfg, &sim_opts([20.0, 150.0, 100.0]));
    let (r, ()) = tune_axis_and(
        &m,
        Axis::X,
        Some(250.0),
        Duration::from_millis(1500),
        || {
            sim.device(0).tmc().lock().unwrap().chips[b].fault = kiseki_sim::TmcFault::BadCrc;
            m.clock().sleep(Duration::from_millis(100));
            sim.device(0).tmc().lock().unwrap().chips[b].fault = kiseki_sim::TmcFault::None;
        },
    );
    let t = r.unwrap_err().to_string();
    assert!(
        t.contains("reading SG_RESULT of stepper `belt-b` failed"),
        "{t}"
    );
    assert!((sim.toolhead()[0] - 270.0).abs() < 0.05, "ran to its end");
    let g = gconf_writes(&sim, b);
    assert!(g.last().unwrap() & SPREAD != 0, "{g:x?}");
    for i in [a, b] {
        assert_eq!(irun_writes(&sim, i).last(), Some(&cs(0.85)), "motor {i}");
    }
    assert_eq!(m.state(), State::Ready);
    drop(m);
    sim.stop();
}

/// A motor of the axis on another device than the DIAG (the Trident with
/// belt-a moved to the EBB36): still refused before anything moves or is
/// written, since the blocking reads would delay the host's stop relay.
#[test]
fn a_motor_on_another_device_than_the_diag_is_refused() {
    let t = std::fs::read_to_string(root().join("configs/printers/trident-manta-ebb36.kdl"))
        .unwrap()
        .replacen(
            "stepper \"belt-a\" motor=\"main:M2\" {\n    rotation-distance 40\n    full-steps-per-rotation 200\n    microsteps 32\n    driver \"tmc2209\" sense-ohm=0.11\n",
            "stepper \"belt-a\" motor=\"tool:E\" {\n    rotation-distance 40\n    full-steps-per-rotation 200\n    microsteps 32\n",
            1,
        )
        .replacen(
            "stepper \"extruder\" motor=\"tool:E\" {",
            "stepper \"extruder\" motor=\"main:M6\" {\n    driver \"tmc2209\" sense-ohm=0.11",
            1,
        )
        .replacen("jumper \"M2-DIAG\" on", "jumper \"M2-DIAG\" off", 1)
        .replacen(
            "endstop stall=\"belt-a\" threshold=100 current=0.4",
            "endstop \"main:M3-STOP\" trigger=\"high\"",
            1,
        );
    let cfg = config_text("tune-two-devices", &t);
    let (m, sim) = bring_up(&cfg, &sim_opts([150.0, 150.0, 100.0]));
    let steps = sim.motor_steps();
    let n = sim.device(0).tmc().lock().unwrap().transactions;
    let n_tool = sim.device(1).tmc().lock().unwrap().transactions;
    let e = m.stall_tune(Axis::X, Some(-100.0)).unwrap_err();
    assert!(matches!(e, MachineError::Refused(_)), "{e:?}");
    let t = e.to_string();
    assert!(
        t.contains("`belt-a`") || t.contains("(belt-a)"),
        "names the motor: {t}"
    );
    assert!(
        t.contains("device `tool`") && t.contains("stop relay"),
        "{t}"
    );
    assert_eq!(sim.motor_steps(), steps, "nothing moved");
    assert_eq!(sim.device(0).tmc().lock().unwrap().transactions, n);
    assert_eq!(
        sim.device(1).tmc().lock().unwrap().transactions,
        n_tool,
        "no driver transaction on `tool` (belt-a's device) either"
    );
    assert_eq!(m.state(), State::Ready);
    drop(m);
    sim.stop();
}

/// The move is a lost reference as a failed homing is, also of an axis that
/// was not homed: another epoch and one event.
#[test]
fn a_tune_is_a_lost_reference() {
    let cfg = ender("tune-epoch", false, false);
    let (m, sim) = bring_up(&cfg, &sim_opts([100.0, 100.0, 50.0]));
    for home in [false, true] {
        if home {
            m.home(&[Axis::X]).unwrap();
        }
        m.take_motor_events();
        let before = m.position().motors[X].reference_epoch;
        m.stall_tune(Axis::X, Some(20.0)).unwrap();
        let e = m.take_motor_events();
        assert_eq!(e.len(), 1, "{e:?}");
        assert_eq!(
            (e[0].change, e[0].axis),
            (MotorChange::Unhomed, Some(Axis::X))
        );
        let at = &m.position().motors[X];
        assert_ne!(at.reference_epoch, before);
        assert_eq!(e[0].motors[0].reference_epoch, at.reference_epoch);
        assert_eq!(e[0].motors[0].usteps, Some(at.usteps));
    }
    drop(m);
    sim.stop();
}
