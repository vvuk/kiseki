// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The StallGuard tuning helper (`Machine::stall_tune`, G-code
//! `STALLGUARD_TUNE`) on the simulator, in virtual time: SG_RESULT read
//! during a move at the homing speed on the SKR's shared UART (Ender 3 with
//! X sensorless), the drivers set up as for homing and restored on every
//! exit (end of travel, stall, abort, device fault, read error), and the
//! refusal on a socket line (Trident).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

mod common;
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
/// restored to SpreadCycle and the run current, the motor not re-enabled.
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
    assert!(!sim.device(0).outputs().enabled[X], "not re-enabled");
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
    assert!(!sim.device(0).outputs().enabled[X], "not re-enabled");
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

/// The Trident's A/B drivers are modules on socket lines: refused before
/// anything moves, naming ksk-jl3z.
#[test]
fn a_socket_line_driver_is_refused() {
    let cfg = config("trident-manta-ebb36.kdl");
    let (m, sim) = bring_up(&cfg, &sim_opts([150.0, 150.0, 100.0]));
    let steps = sim.motor_steps();
    let writes = sim.device(0).tmc().lock().unwrap().chips[0].writes.len();
    let e = m.stall_tune(Axis::X, None).unwrap_err();
    assert!(matches!(e, MachineError::Refused(_)), "{e:?}");
    let t = e.to_string();
    assert!(t.contains("socket") && t.contains("ksk-jl3z"), "{t}");
    assert_eq!(sim.motor_steps(), steps);
    assert_eq!(
        sim.device(0).tmc().lock().unwrap().chips[0].writes.len(),
        writes
    );
    assert_eq!(m.state(), State::Ready);
    drop(m);
    sim.stop();
}
