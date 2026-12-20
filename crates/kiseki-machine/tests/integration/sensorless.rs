// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Sensorless homing (TMC2209 StallGuard4 on DIAG) on the simulator, in
//! virtual time: the Trident example (CoreXY, A/B socket modules on the
//! Octopus, SpreadCycle switched to StealthChop for homing and back), an
//! Ender 3 variant (soldered TMC2209s on the SKR's shared UART), and the
//! failure paths (never stalls, stalls at once, DIAG active at arm).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common;
use common::*;
use kiseki_config::Axis;
use kiseki_machine::*;
use kiseki_sim::{InputSource, StallFault};

const GCONF: u8 = 0x00;
const SPREAD: u32 = 1 << 2;

fn trident() -> kiseki_config::PrinterConfig {
    config("trident-manta-ebb36.kdl")
}

const IHOLD_IRUN: u8 = 0x10;

/// IRUN (current scale) of `amps` with the Trident's 0.11 Ohm modules.
fn cs(amps: f64) -> u8 {
    kiseki_host::tmc2209::current_setting(amps, 0.11)
        .unwrap()
        .cs
}

/// IRUN of each IHOLD_IRUN write to `motor`'s simulated TMC2209.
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

const CHOPCONF: u8 = 0x6C;
const VSENSE: u32 = 1 << 17;
/// Sense resistor of the Trident's TMC2209 modules, Ohm.
const SENSE: f64 = 0.11;

/// RMS current of current scale `cs` at `motor`'s CHOPCONF.vsense now
/// (datasheet Rev. 1.09 section 9, p. 53). A scale alone is not a current:
/// on 0.11 Ohm, 0.85 A is CS 14 at vsense 0 and 0.4 A CS 12 at vsense 1.
fn decode(t: &kiseki_sim::SimTmc2209, cs: u8) -> f64 {
    kiseki_host::tmc2209::CurrentSetting {
        vsense: t.raw(CHOPCONF) & VSENSE != 0,
        cs,
    }
    .irms(SENSE)
}

/// The run current `motor`'s simulated TMC2209 is set to now, in amps:
/// IRUN with CHOPCONF.vsense.
fn amps(sim: &kiseki_machine::sim::SimPrinter, motor: usize) -> f64 {
    let t = sim.device(0).tmc();
    let t = t.lock().unwrap();
    let c = &t.chips[motor];
    decode(c, ((c.raw(IHOLD_IRUN) >> 8) & 0x1F) as u8)
}

/// The current the driver of `motor` reports driving now, in amps
/// (DRV_STATUS.CS_ACTUAL with vsense); 0 when the motor is released.
fn actual_amps(sim: &kiseki_machine::sim::SimPrinter, motor: usize) -> f64 {
    let t = sim.device(0).tmc();
    let t = t.lock().unwrap();
    let c = &t.chips[motor];
    if !c.enabled {
        return 0.0;
    }
    decode(c, c.cs_actual())
}

/// `got` is the setting for `want` amps: at most `want` and within one
/// current-scale step of it (a vsense left at the other value is about a
/// factor two off).
#[track_caller]
fn assert_amps(got: f64, want: f64, what: &str) {
    let s = kiseki_host::tmc2209::current_setting(want, SENSE).unwrap();
    let step =
        s.vfs() / 32.0 / (SENSE + kiseki_host::tmc2209::R_INTERNAL) / std::f64::consts::SQRT_2;
    assert!(
        got <= want + 1e-9 && want - got < step,
        "{what}: {got:.3} A, want {want} A (setting {s:?}, step {step:.3} A)"
    );
}

/// The decoded current rejects a restore that wrote IRUN back but left
/// vsense at the homing value (the check every test below relies on).
#[test]
fn a_run_irun_with_the_homing_vsense_is_not_the_run_current() {
    let (run, home) = (
        kiseki_host::tmc2209::current_setting(0.85, SENSE).unwrap(),
        kiseki_host::tmc2209::current_setting(0.4, SENSE).unwrap(),
    );
    assert_eq!((run.cs, run.vsense), (14, false));
    assert_eq!((home.cs, home.vsense), (12, true));
    let mixed = kiseki_host::tmc2209::CurrentSetting {
        vsense: home.vsense,
        cs: run.cs,
    }
    .irms(SENSE);
    let r = std::panic::catch_unwind(|| assert_amps(mixed, 0.85, "mixed"));
    assert!(
        r.is_err(),
        "IRUN 14 at vsense 1 ({mixed:.3} A) passed as 0.85 A"
    );
    assert_amps(run.irms(SENSE), 0.85, "run");
    assert_amps(home.irms(SENSE), 0.4, "home");
}

/// The same on the simulated chip: after a homing, force vsense back to 1
/// on one motor (IRUN untouched): its decoded current is no longer the
/// run current.
#[test]
fn the_decoded_current_sees_a_stale_vsense_on_the_chip() {
    let cfg = trident();
    let (m, sim) = bring_up(&cfg, &sim_opts([150.0, 150.0, 100.0]));
    m.home(&[Axis::X]).unwrap();
    assert_amps(amps(&sim, 1), 0.85, "restored");
    {
        let t = sim.device(0).tmc();
        let mut t = t.lock().unwrap();
        let v = t.chips[1].raw(CHOPCONF) | VSENSE;
        t.chips[1].set_raw(CHOPCONF, v);
    }
    let a = amps(&sim, 1);
    assert!((a - 0.459).abs() < 0.01, "IRUN 14 at vsense 1: {a}");
    assert!(std::panic::catch_unwind(|| assert_amps(a, 0.85, "stale")).is_err());
    drop(m);
    sim.stop();
}

/// Motor indices of belt-b, belt-a on the Manta (M1, M2).
const AB: [usize; 2] = [0, 1];

/// Driver releases of `motor` since boot (the simulated ENABLE line going
/// inactive).
fn releases(sim: &kiseki_machine::sim::SimPrinter, motor: usize) -> u32 {
    sim.device(0).outputs().releases[motor]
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
    assert!((th[0] - retracted(&cfg, Axis::X)).abs() < 0.05, "{th:?}");
    assert!((th[1] - retracted(&cfg, Axis::Y)).abs() < 0.05, "{th:?}");
    let truths = sim.truths();
    assert!(truths.iter().any(|t| t.axis == Axis::X));
    assert!(truths.iter().any(|t| t.axis == Axis::Y));
    // Each homing switched its DIAG motor to StealthChop and back; with
    // `current=0.4` both belt motors were set to the homing current for
    // each axis and back (the other motor stays in SpreadCycle). Only
    // what changes is written (ksk-k5sd): GCONF only on the DIAG motor.
    let (home, run) = (cs(0.4), cs(0.85));
    let st = |g: &[u32]| g.iter().map(|v| v & SPREAD == 0).collect::<Vec<_>>();
    // Motor 0 (B, X's DIAG): setup, X StealthChop, X restore.
    let g = gconf_writes(&sim, 0);
    assert_eq!(st(&g), [false, true, false], "{g:x?}");
    let g = gconf_writes(&sim, 1);
    assert_eq!(st(&g), [false, true, false], "{g:x?}");
    for motor in AB {
        assert_eq!(
            irun_writes(&sim, motor),
            [run, home, run, home, run],
            "motor {motor}"
        );
        assert_amps(
            amps(&sim, motor),
            0.85,
            &format!("motor {motor} back at run current"),
        );
        assert_amps(
            actual_amps(&sim, motor),
            0.85,
            &format!("motor {motor} driven at"),
        );
    }
    assert!(sim.device(0).outputs().enabled[0] && sim.device(0).outputs().enabled[1]);
    for motor in AB {
        assert_eq!(releases(&sim, motor), 0, "motor {motor} never released");
    }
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

/// ksk-k5sd: sensorless homing of X and Y on the Trident (SpreadCycle
/// DIAG steppers, `current=0.4`) never releases a belt motor, and no coil
/// current between two register writes exceeds the higher of the run
/// (0.85 A) and the homing current: replayed from each chip's write log
/// (IHOLD_IRUN with CHOPCONF.vsense after every write since bring-up).
#[test]
fn homing_never_releases_and_never_overdrives_between_writes() {
    let cfg = trident();
    let (m, sim) = bring_up(&cfg, &sim_opts([150.0, 150.0, 100.0]));
    let n0: Vec<usize> = {
        let t = sim.device(0).tmc();
        let t = t.lock().unwrap();
        AB.iter().map(|&i| t.chips[i].writes.len()).collect()
    };
    let done = std::sync::atomic::AtomicBool::new(false);
    let (r, enabled) = std::thread::scope(|s| {
        let clk = m.clock();
        let (done, mm) = (&done, &m);
        let h = clk
            .spawn_scoped(s, "home", move || {
                let r = mm.home(&[Axis::X, Axis::Y]);
                done.store(true, std::sync::atomic::Ordering::SeqCst);
                r
            })
            .unwrap();
        // Sample the ENABLE state through the homing too.
        let mut all = true;
        for _ in 0..4_000 {
            if done.load(std::sync::atomic::Ordering::SeqCst) {
                break;
            }
            let o = sim.device(0).outputs();
            all &= AB.iter().all(|&i| o.enabled[i]);
            clk.sleep(std::time::Duration::from_millis(5));
        }
        (h.join().unwrap(), all)
    });
    r.unwrap();
    assert!(enabled, "a belt motor was seen released");
    let t = sim.device(0).tmc();
    let t = t.lock().unwrap();
    for (k, &i) in AB.iter().enumerate() {
        assert_eq!(releases(&sim, i), 0, "motor {i}");
        let (mut chop, mut ii) = (0u32, 0u32);
        let mut changes = 0;
        for (n, &(reg, v)) in t.chips[i].writes.iter().enumerate() {
            match reg {
                CHOPCONF => chop = v,
                IHOLD_IRUN => ii = v,
                _ => continue,
            }
            if n < n0[k] {
                continue;
            }
            changes += 1;
            let at = |cs: u32| {
                kiseki_host::tmc2209::CurrentSetting {
                    vsense: chop & VSENSE != 0,
                    cs: (cs & 0x1F) as u8,
                }
                .irms(SENSE)
            };
            let (run, hold) = (at(ii >> 8), at(ii));
            assert!(
                run <= 0.85 + 1e-9 && hold <= 0.85 / 2.0 + 1e-9,
                "motor {i}, write {n} ({reg:#x} = {v:#x}): run {run:.3} A, hold {hold:.3} A"
            );
        }
        // Two axes, each a change and a restore with a vsense flip: two
        // writes per change (IHOLD_IRUN and CHOPCONF).
        assert_eq!(changes, 8, "motor {i}");
    }
    drop(t);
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
    for motor in AB {
        assert_eq!(
            irun_writes(&sim, motor),
            [cs(0.85), cs(0.4), cs(0.85)],
            "motor {motor}: run current restored after the missed stall"
        );
    }
    // At most travel + 2 x retract (420 mm) from 150 mm, toward the
    // homing end.
    let moved = (sim.toolhead()[0] - 150.0) * homing_sign(&cfg, Axis::X);
    assert!(moved > 0.0 && moved <= 420.0 + 0.1, "{moved}");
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
    // The back-off and the second approach ran at the homing current; one
    // set-up and one restore per motor, not one per approach.
    for motor in AB {
        assert_eq!(
            irun_writes(&sim, motor),
            [cs(0.85), cs(0.4), cs(0.85)],
            "motor {motor}"
        );
    }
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
    for motor in AB {
        assert_eq!(
            irun_writes(&sim, motor),
            [cs(0.85)],
            "motor {motor}: the current never changed"
        );
    }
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
    let want = retracted(&cfg, Axis::X);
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
    for s in cfg
        .steppers
        .iter_mut()
        .filter(|s| crate::common::role_moves(s.drives, Axis::X))
    {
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

/// X at `at` is under way from 150 mm toward its homing end, still more
/// than 10 mm short of it.
#[track_caller]
fn assert_mid_approach(cfg: &kiseki_config::PrinterConfig, at: f64) {
    let dir = homing_sign(cfg, Axis::X);
    let end = cfg.axis(Axis::X).homing.as_ref().unwrap().position;
    assert!(
        (at - 150.0) * dir > 0.5 && (end - at) * dir > 10.0,
        "not mid-approach at {at}"
    );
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

/// M1: a failed register write of the chopper switch faults the machine
/// (heaters off, homed cleared): it never stays Ready with the DIAG
/// driver half switched and the other axis still homed. The motor whose
/// retune failed after a write is released (its driver may be between two
/// settings); the others are not (ksk-k5sd).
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
        e.to_string().contains("marked unconfigured and released"),
        "{e}"
    );
    assert_eq!(
        releases(&sim, 0),
        1,
        "the DIAG motor, its retune failed after a write, is released"
    );
    assert!(!sim.device(0).outputs().enabled[0]);
    assert_eq!(sim.motor_steps(), before, "nothing moved");
    // belt-a (motor 1) was set first, at the homing current, before
    // belt-b's switch failed: restored to the run current, never
    // released.
    assert_eq!(
        irun_writes(&sim, 1),
        [cs(0.85), cs(0.4), cs(0.85), cs(0.4), cs(0.85)],
        "A: bring-up, Y homing and back, X set-up and restore"
    );
    assert_amps(amps(&sim, 1), 0.85, "A restored");
    assert_eq!(releases(&sim, 1), 0, "A never released");
    // B was touched: recovery stops at Connected, enable waits for a new
    // driver setup.
    sim.device(0).tmc().lock().unwrap().chips[0].fault = kiseki_sim::TmcFault::None;
    assert_eq!(m.recover().unwrap(), State::Connected);
    assert!(m.enable().is_err(), "no enable with a stale driver");
    m.configure().unwrap();
    m.enable().unwrap();
    assert_eq!(m.state(), State::Ready);
    for motor in AB {
        assert_amps(
            amps(&sim, motor),
            0.85,
            &format!("motor {motor} set up again"),
        );
        assert_amps(
            actual_amps(&sim, motor),
            0.85,
            &format!("motor {motor} driven at"),
        );
    }
    drop(m);
    sim.stop();
}

/// A halt that lands while the drivers are restored after a successful
/// approach: the restore completes (run current), but `home` reports the
/// halt, never success on a Faulted machine.
#[test]
fn a_halt_during_the_final_restore_is_an_error() {
    let cfg = trident();
    let (m, sim) = bring_up(&cfg, &sim_opts([150.0, 150.0, 100.0]));
    let clk = m.clock();
    let (r, halted) = std::thread::scope(|s| {
        let h = clk.spawn_scoped(s, "home", || m.home(&[Axis::X])).unwrap();
        // The restore runs in reverse order: B (motor 0) first, then A.
        // Halt once B's run current is back and A's restore is still to
        // come (bring-up, homing, restore = three IRUN writes on B; two on
        // A).
        let mut halted = false;
        for _ in 0..20_000 {
            if irun_writes(&sim, 0).len() >= 3 {
                halted = irun_writes(&sim, 1).len() == 2;
                m.halt("test halt in the restore");
                break;
            }
            clk.sleep(std::time::Duration::from_millis(2));
        }
        (h.join().unwrap(), halted)
    });
    assert!(halted, "the halt landed between B's and A's restore");
    let e = r.unwrap_err();
    assert!(matches!(e, MachineError::Faulted(_)), "{e:?}");
    assert!(matches!(m.state(), State::Faulted(_)), "{:?}", m.state());
    assert_eq!(m.homed(), [false; 3]);
    for motor in AB {
        assert_amps(amps(&sim, motor), 0.85, &format!("motor {motor} restored"));
    }
    // Restores succeeded: recovery does not demand a new driver setup.
    assert_ne!(m.recover().unwrap(), State::Connected);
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
        // The restore ran (or was tried) on the faulted machine without a
        // release.
        assert_eq!(releases(&sim, 0), 0, "{flag:?}");
        drop(m);
        sim.stop();
    }
}

/// M3 (b): the restore after the approach fails (writes lost) -> Faulted;
/// the motor whose restore failed is released at once, the other is not;
/// recovery releases every motor.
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
    assert_eq!(releases(&sim, 0), 1, "B: its restore failed after a write");
    assert!(!sim.device(0).outputs().enabled[0]);
    assert_eq!(releases(&sim, 1), 0, "A: restored, never released");
    let g = gconf_writes(&sim, 0);
    assert_eq!(
        g.len(),
        2,
        "setup and StealthChop; the restore was lost: {g:x?}"
    );
    // B's registers are left at the homing current (released); A,
    // restored independently, is back at the run current.
    assert_amps(amps(&sim, 0), 0.4, "B: the lost restore");
    assert_amps(amps(&sim, 1), 0.85, "A: restored");
    // Recovery must not lead to motion at the wrong current: Connected,
    // every motor released, enable refused until the drivers are set up
    // again.
    sim.device(0).tmc().lock().unwrap().chips[0].fault = kiseki_sim::TmcFault::None;
    assert_eq!(m.recover().unwrap(), State::Connected);
    assert!(sim.device(0).outputs().enabled.iter().all(|e| !e));
    assert!(m.enable().is_err(), "no enable with a stale driver");
    m.configure().unwrap();
    assert_amps(amps(&sim, 0), 0.85, "set up again at the run current");
    assert!(gconf_writes(&sim, 0).last().unwrap() & SPREAD != 0);
    m.enable().unwrap();
    assert_eq!(m.state(), State::Ready);
    drop(m);
    sim.stop();
}

/// The homing current (`current=0.4`): both belt motors run at it during
/// the approach (IRUN and the driver's CS_ACTUAL, each with vsense, as
/// amps), the DIAG motor in
/// StealthChop, and both are back at the run current after the homing.
#[test]
fn homing_current_is_applied_to_both_belt_motors_during_the_move() {
    let cfg = trident();
    let st = cfg.axis(Axis::X).stall.clone().unwrap();
    assert_eq!(st.current, Some(0.4));
    let (m, sim) = bring_up(&cfg, &sim_opts([150.0, 150.0, 100.0]));
    for motor in AB {
        assert_amps(actual_amps(&sim, motor), 0.85, "prints at run current");
    }
    let (r, during) = home_and(&m, Axis::X, std::time::Duration::from_millis(1000), || {
        let at = sim.toolhead()[0];
        let c: Vec<(f64, f64)> = AB
            .iter()
            .map(|&i| (amps(&sim, i), actual_amps(&sim, i)))
            .collect();
        (at, c)
    });
    r.unwrap();
    let (at, c) = during;
    assert_mid_approach(&cfg, at);
    for (motor, (i, a)) in AB.iter().zip(c) {
        assert_amps(i, 0.4, &format!("motor {motor} set during the approach"));
        assert_amps(a, 0.4, &format!("motor {motor} driven during the approach"));
    }
    for motor in AB {
        assert_amps(amps(&sim, motor), 0.85, &format!("motor {motor} restored"));
        assert_amps(
            actual_amps(&sim, motor),
            0.85,
            &format!("motor {motor} driven at"),
        );
    }
    assert!(m.homed()[0]);
    assert_eq!(m.state(), State::Ready);
    drop(m);
    sim.stop();
}

/// Without `current=` nothing but the DIAG motor's chopper changes: the
/// other belt motor is not rewritten and no current changes.
#[test]
fn without_a_homing_current_only_the_chopper_switches() {
    let t = trident_text().replace(" current=0.4", "");
    let cfg = config_text("sensorless-no-current", &t);
    assert_eq!(cfg.axis(Axis::X).stall.as_ref().unwrap().current, None);
    let (m, sim) = bring_up(&cfg, &sim_opts([150.0, 150.0, 100.0]));
    m.home(&[Axis::X]).unwrap();
    assert_eq!(gconf_writes(&sim, 0).len(), 3, "B: setup, switch, restore");
    assert_eq!(gconf_writes(&sim, 1).len(), 1, "A: not rewritten");
    assert_eq!(irun_writes(&sim, 0), [cs(0.85)], "B: the current untouched");
    assert_eq!(releases(&sim, 0), 0, "the switch released nothing");
    drop(m);
    sim.stop();
}

/// A halt (emergency stop) during the approach: the homing ends, the
/// machine is Faulted and both drivers are back at the run current.
#[test]
fn halt_during_the_approach_restores_the_run_current() {
    let cfg = trident();
    let (m, sim) = bring_up(&cfg, &sim_opts([150.0, 150.0, 100.0]));
    let (r, ()) = home_and(&m, Axis::Y, std::time::Duration::from_millis(1000), || {
        m.halt("test halt");
    });
    assert!(r.is_err());
    assert!(matches!(m.state(), State::Faulted(_)));
    for motor in AB {
        assert_amps(amps(&sim, motor), 0.85, &format!("motor {motor} restored"));
    }
    // Restores succeeded: recovery does not demand a new driver setup.
    assert_ne!(m.recover().unwrap(), State::Connected);
    drop(m);
    sim.stop();
}

/// The restore of the motor that only had its current changed (A, while X
/// homes on B's DIAG) fails: Faulted naming the run current, and recovery
/// leaves the machine Connected until the drivers are set up again.
#[test]
fn a_failed_run_current_restore_faults_and_forces_a_new_driver_setup() {
    let cfg = trident();
    let (m, sim) = bring_up(&cfg, &sim_opts([150.0, 150.0, 100.0]));
    let (r, ()) = home_and(&m, Axis::X, std::time::Duration::from_millis(1000), || {
        sim.device(0).tmc().lock().unwrap().chips[1].fault = kiseki_sim::TmcFault::DropWrites;
    });
    let e = r.unwrap_err();
    let t = e.to_string();
    assert!(matches!(e, MachineError::Faulted(_)), "{e:?}");
    assert!(
        t.contains("restoring run current 0.85 A on stepper `belt-a`"),
        "{t}"
    );
    assert!(matches!(m.state(), State::Faulted(_)));
    assert_amps(amps(&sim, 1), 0.4, "A left at the homing current");
    assert_amps(amps(&sim, 0), 0.85, "B restored");
    sim.device(0).tmc().lock().unwrap().chips[1].fault = kiseki_sim::TmcFault::None;
    assert_eq!(m.recover().unwrap(), State::Connected);
    assert!(m.enable().is_err());
    m.configure().unwrap();
    assert_amps(amps(&sim, 1), 0.85, "A set up again");
    drop(m);
    sim.stop();
}

/// The Manta's link is cut mid-approach: Faulted; the restore cannot reach
/// the drivers, which the message says; recovery refuses (link lost: the
/// session restarts, which sets every driver up again).
#[test]
fn a_link_loss_during_the_approach_faults_and_names_the_failed_restore() {
    use kiseki_machine::sim::{Reattach, SimPrinter};
    let cfg = trident();
    let (sim, links) = SimPrinter::spawn(&cfg, &sim_opts([150.0, 150.0, 100.0])).unwrap();
    let mut ports: Vec<Reattach> = links
        .into_iter()
        .map(|l| Reattach::new(l).unwrap())
        .collect();
    let links: Vec<MachineLink> = ports.iter_mut().map(Reattach::link).collect();
    let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    let (r, ()) = home_and(&m, Axis::X, std::time::Duration::from_millis(1000), || {
        ports[0].sever();
    });
    let e = r.unwrap_err();
    let t = e.to_string();
    assert!(matches!(e, MachineError::Faulted(_)), "{e:?}");
    assert!(t.contains("restoring"), "the failed restore is named: {t}");
    assert!(matches!(m.state(), State::Faulted(_)));
    assert!(m.recover().is_err(), "link lost: no recovery");
    assert!(matches!(m.state(), State::Faulted(_)));
    drop(m);
    sim.stop();
}

/// M3 (a): abort during the approach: Faulted (abort is a fault), the
/// restore to SpreadCycle still runs, nothing is released by the homing.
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
    assert_mid_approach(&cfg, at);
    assert!(matches!(m.state(), State::Faulted(_)));
    assert_eq!(m.homed(), [false; 3]);
    assert!(sim.truths().iter().all(|t| t.axis != Axis::X));
    // Y's homing changed only motor 0's current (no GCONF write), then X:
    // StealthChop and the restore.
    let g = gconf_writes(&sim, 0);
    assert_eq!(g.len(), 3, "setup, StealthChop, restore: {g:x?}");
    assert!(g[1] & SPREAD == 0 && g[2] & SPREAD != 0, "{g:x?}");
    assert_eq!(releases(&sim, 0), 0, "never released");
    // Both belt motors back at the run current.
    for motor in AB {
        assert_amps(amps(&sim, motor), 0.85, &format!("motor {motor}"));
    }
    drop(m);
    sim.stop();
}

/// M3 (c): a device fault during the approach: Faulted, the restore
/// attempted, nothing released by the homing.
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
    assert_eq!(releases(&sim, 0), 0, "never released");
    for motor in AB {
        assert_amps(amps(&sim, motor), 0.85, &format!("motor {motor} restored"));
    }
    drop(m);
    sim.stop();
}

/// M3, revised by ksk-exc3 (socket lines timed by DMA, no quiet-device
/// rule): a driver register write while a stop group is armed goes
/// through as on a board bus; the full setup of an enabled motor's driver
/// is still refused by the host ("motor N is enabled": the setup marks it
/// configured, which the device refuses on an enabled motor).
#[test]
fn a_register_write_while_a_stop_group_is_armed_follows_the_board_bus_rule() {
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
        kiseki_host::tmc2209::setup(c, 0, &s).unwrap();
        c.enable_motor(1, true).unwrap();
        let e = kiseki_host::tmc2209::setup(c, 1, &s)
            .unwrap_err()
            .to_string();
        assert!(e.contains("motor 1 is enabled"), "{e}");
        c.request::<kiseki_proto::GroupDisarmEp>(&g).unwrap();
    });
    assert_eq!(writes(), n0 + 1, "the setup with the group armed wrote");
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
    // under 100 us any more. (At 400 us the fastest of a window of noisy
    // samples can pin it under 100 us since ksk-23tv, rightly.)
    let (jh, ju) = sim.jitter(0).unwrap();
    jh.set(std::time::Duration::from_millis(3));
    ju.set(std::time::Duration::from_millis(3));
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

/// Motor indices of z-front-left, z-rear, z-front-right on the Manta (M3,
/// M4, M5).
const Z: [usize; 3] = [2, 3, 4];

/// ksk-cibe: Z homed sensorless on z-rear's DIAG, a SpreadCycle stepper,
/// with `current=0.3` (run current 0.6 A): every Z motor runs at the homing
/// current for the approach, z-rear in StealthChop, and all three are back
/// at the run current, z-rear in SpreadCycle, afterwards; no Z motor is
/// ever released (sampled through the homing and counted), so the bed
/// cannot drop.
#[test]
fn z_homes_sensorless_with_a_homing_current_and_never_releases_a_z_motor() {
    let cfg = sensorless_z_config();
    let st = cfg.axis(Axis::Z).stall.clone().unwrap();
    assert_eq!(cfg.steppers[st.stepper].name, "z-rear");
    assert_eq!(st.current, Some(0.3));
    assert_eq!(cfg.axis(Axis::Z).homing.as_ref().unwrap().xy, Some(Z_XY));
    for (&i, name) in Z.iter().zip(["z-front-left", "z-rear", "z-front-right"]) {
        let s = cfg.steppers.iter().find(|s| s.name == name).unwrap();
        assert_eq!(usize::from(s.motor.index), i, "{name}");
    }
    let (m, sim) = bring_up(&cfg, &sim_opts([150.0, 150.0, 100.0]));
    m.home(&[Axis::X, Axis::Y]).unwrap();
    // X/Y homing leaves the toolhead away from `xy-position`.
    let th = sim.toolhead();
    assert!(
        (th[0] - Z_XY.0).abs() > 10.0 || (th[1] - Z_XY.1).abs() > 10.0,
        "{th:?}"
    );
    let rear = Z[1];
    {
        let g = gconf_writes(&sim, rear);
        assert_eq!(g.len(), 1, "bring-up only: {g:x?}");
        assert!(g[0] & SPREAD != 0, "z-rear prints in SpreadCycle");
    }
    let done = std::sync::atomic::AtomicBool::new(false);
    let (r, enabled, during, xy_at_setup) = std::thread::scope(|s| {
        let clk = m.clock();
        let (done, mm) = (&done, &m);
        let h = clk
            .spawn_scoped(s, "home", move || {
                let r = mm.home(&[Axis::Z]);
                done.store(true, std::sync::atomic::Ordering::SeqCst);
                r
            })
            .unwrap();
        // ENABLE of every Z motor sampled through the homing, and the
        // drive of each seen while the bed moves at the homing current.
        let mut all = true;
        let mut during: Option<ZApproach> = None;
        let mut xy_at_setup = None;
        let z0 = sim.toolhead()[2];
        for _ in 0..40_000 {
            if done.load(std::sync::atomic::Ordering::SeqCst) {
                break;
            }
            let o = sim.device(0).outputs();
            all &= Z.iter().all(|&i| o.enabled[i]);
            // z-rear's switch to StealthChop: where the toolhead stands
            // when the drivers are set up for the homing.
            if xy_at_setup.is_none() && gconf_writes(&sim, rear).len() > 1 {
                xy_at_setup = Some(sim.toolhead());
            }
            if during.is_none() && z0 - sim.toolhead()[2] > 5.0 {
                during = Some((
                    Z.iter()
                        .map(|&i| (amps(&sim, i), actual_amps(&sim, i)))
                        .collect(),
                    sim.toolhead(),
                ));
            }
            clk.sleep(std::time::Duration::from_millis(5));
        }
        (h.join().unwrap(), all, during, xy_at_setup)
    });
    let reps = r.unwrap();
    assert_eq!(reps.len(), 1);
    assert!(enabled, "a Z motor was seen released");
    let (during, th_during) = during.expect("sampled mid-approach");
    // ksk-cibe review 1: Z homes at `xy-position`, as on the switch path;
    // the drivers are set up there, the approach runs there.
    let at_xy = |th: [f64; 3], what: &str| {
        assert!(
            (th[0] - Z_XY.0).abs() < 0.1 && (th[1] - Z_XY.1).abs() < 0.1,
            "{what} at {th:?}, not at xy-position {Z_XY:?}"
        );
    };
    at_xy(xy_at_setup.expect("setup seen"), "drivers set up");
    at_xy(th_during, "Z approach");
    at_xy(sim.toolhead(), "Z homed");
    // Sense resistor 0.11 Ohm on the Z modules, as on the belts.
    for (&i, (set, driven)) in Z.iter().zip(during) {
        assert_amps(set, 0.3, &format!("Z motor {i} set during the approach"));
        assert_amps(
            driven,
            0.3,
            &format!("Z motor {i} driven during the approach"),
        );
    }
    assert!(m.homed()[2]);
    assert!(sim.truths().iter().any(|t| t.axis == Axis::Z));
    for i in Z {
        assert_eq!(releases(&sim, i), 0, "Z motor {i} never released");
        assert!(sim.device(0).outputs().enabled[i], "Z motor {i} enabled");
        assert_amps(
            amps(&sim, i),
            0.6,
            &format!("Z motor {i} back at run current"),
        );
        assert_amps(actual_amps(&sim, i), 0.6, &format!("Z motor {i} driven at"));
    }
    // z-rear: switched to StealthChop for the approach and back.
    let g = gconf_writes(&sim, rear);
    assert_eq!(
        g.iter().map(|v| v & SPREAD == 0).collect::<Vec<_>>(),
        [false, true, false],
        "{g:x?}"
    );
    // The other Z motors keep SpreadCycle: GCONF not rewritten.
    assert_eq!(gconf_writes(&sim, Z[0]).len(), 1);
    assert_eq!(gconf_writes(&sim, Z[2]).len(), 1);
    assert_eq!(m.state(), State::Ready);
    drop(m);
    sim.stop();
}

/// A halt (emergency stop) during the sensorless Z approach: the homing
/// ends Faulted, every Z motor stays enabled (never released, so the bed
/// cannot drop) and is back at its run current, z-rear in SpreadCycle.
#[test]
fn halt_during_the_sensorless_z_approach_keeps_every_z_motor_enabled() {
    let cfg = sensorless_z_config();
    let (m, sim) = bring_up(&cfg, &sim_opts([150.0, 150.0, 100.0]));
    m.home(&[Axis::X, Axis::Y]).unwrap();
    let z0 = sim.toolhead()[2];
    let (r, mid) = home_and(&m, Axis::Z, std::time::Duration::ZERO, || {
        // Wait until the bed is moving at the homing current, then halt.
        let mut mid = false;
        for _ in 0..20_000 {
            if z0 - sim.toolhead()[2] > 5.0 {
                mid = true;
                break;
            }
            m.clock().sleep(std::time::Duration::from_millis(5));
        }
        m.halt("test halt");
        mid
    });
    assert!(mid, "the approach was not seen");
    assert!(r.is_err());
    assert!(matches!(m.state(), State::Faulted(_)));
    for i in Z {
        assert_eq!(releases(&sim, i), 0, "Z motor {i} never released");
        assert!(sim.device(0).outputs().enabled[i], "Z motor {i} enabled");
        assert_amps(amps(&sim, i), 0.6, &format!("Z motor {i} restored"));
    }
    assert!(gconf_writes(&sim, Z[1]).last().unwrap() & SPREAD != 0);
    drop(m);
    sim.stop();
}

/// `STALLGUARD_TUNE AXIS=Z` tunes in place (user decision 2026-12-07): it
/// never moves X/Y to the Z homing point, with X/Y unhomed or homed, and
/// releases no Z motor.
#[test]
fn stall_tune_on_z_does_not_move_x_or_y() {
    let cfg = sensorless_z_config();
    let (m, sim) = bring_up(&cfg, &sim_opts([150.0, 150.0, 100.0]));
    let before = sim.toolhead();
    m.stall_tune(Axis::Z, Some(20.0)).unwrap();
    let th = sim.toolhead();
    assert_eq!(
        (th[0], th[1]),
        (before[0], before[1]),
        "X/Y unhomed: {th:?}"
    );
    assert!(
        (th[2] - before[2] - 20.0).abs() < 0.1,
        "Z moved 20 mm up: {th:?}"
    );
    m.home(&[Axis::X, Axis::Y]).unwrap();
    let before = sim.toolhead();
    assert!((before[0] - Z_XY.0).abs() > 10.0 || (before[1] - Z_XY.1).abs() > 10.0);
    m.stall_tune(Axis::Z, Some(20.0)).unwrap();
    let th = sim.toolhead();
    assert_eq!((th[0], th[1]), (before[0], before[1]), "X/Y homed: {th:?}");
    for i in Z {
        assert_eq!(releases(&sim, i), 0, "Z motor {i} never released");
    }
    drop(m);
    sim.stop();
}

/// Set and driven amps of each Z motor, and the toolhead, mid-approach.
type ZApproach = (Vec<(f64, f64)>, [f64; 3]);

/// `xy-position` of Z in the Trident config.
const Z_XY: (f64, f64) = (150.0, 100.0);

/// The Trident with Z homed sensorless on z-rear's DIAG (SpreadCycle),
/// `current=0.3`, one approach at 12 mm/s; z-tilt, bed mesh and the
/// probe offset removed (they refuse a sensorless Z).
fn sensorless_z_config() -> kiseki_config::PrinterConfig {
    let mut t = trident_text()
        .replace("jumper \"M4-DIAG\" off", "jumper \"M4-DIAG\" on")
        .replace(
            "endstop \"tool:ENDSTOP-PB6\" trigger=\"high\"",
            "endstop stall=\"z-rear\" threshold=50 current=0.3",
        )
        .replace(
            "speed 5\n        second-speed 2\n        retract 3",
            "speed 12\n        retract 3",
        )
        .replace("    probe-offset x=0 y=0\n", "");
    for block in ["\nz-tilt {", "\nbed-mesh {"] {
        let i = t.find(block).unwrap();
        let j = i + t[i..].find("\n}\n").unwrap() + 2;
        t.replace_range(i..j, "");
    }
    config_text("sensorless-z", &t)
}
