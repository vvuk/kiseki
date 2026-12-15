// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Precisely timed step output end to end (`docs/step-timing-proposal.md`,
//! interval mechanism, user decision 2026-11-29): the Ender 3 example on a
//! simulated device at 5 kHz (the G0 timed firmware's rate) with the G0
//! timed back end (per-motor
//! entries, the firmware's event handler on a simulated counter), homing,
//! a constant speed move and a real print fragment, in virtual time.
//! Checked: every position the host sees is bit-exact (motors = host
//! mirror = targets), every step lies in its own sample's window, step
//! times are within the chord bound of the ideal trajectory, intervals at
//! constant speed are uniform to 1 us, and the same scenario on the burst
//! back end shows the intervals it replaces.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_gcode::Interpreter;
use kiseki_gcode::testprint::{Heat, TestPrint, generate};
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::{Machine, MachineOptions, State};
use kiseki_motion_eval::{FRAC_BITS, ONE};
use kiseki_sim::{SimOutputs, SimStepOutput, SimTimedSpec};
use std::path::{Path, PathBuf};

/// 5 kHz on the simulator's 10 MHz clock (the G0 timed firmware's rate).
pub(super) const MT: u32 = SimTimedSpec::G0_MOTION_TICK_TICKS;
/// The tolerance unit: 1 us (the handler's group window and the counter's
/// resolution are below it).
const SLOT: u32 = 10;

fn config() -> PrinterConfig {
    let root: PathBuf = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            root.join("configs/printers/ender3-skr-mini-test-fixture.kdl"),
            &LoadOptions {
                board_dirs: Vec::new(),
                ..Default::default()
            },
        )
        .unwrap(),
    )
}

pub(super) struct Outcome {
    pub(super) out: SimOutputs,
    /// Segments with a cubic term the device received.
    pub(super) cubics: usize,
    /// First and last step index of the X cruise (middle third of the
    /// constant-speed move).
    cruise: (usize, usize),
    homed: Vec<i64>,
    final_steps: Vec<i64>,
}

pub(super) fn scenario(output: SimStepOutput) -> Outcome {
    scenario_with(output, 0.4)
}

/// [`scenario`] with the print fragment's chord length (mm).
pub(super) fn scenario_with(output: SimStepOutput, chord: f64) -> Outcome {
    let timed = output != SimStepOutput::Burst;
    let cfg = config();
    let (sim, links) = SimPrinter::spawn(
        &cfg,
        &SimOptions {
            clock: Some(kiseki_time::World::new(5)),
            start: Some([150.0, 150.0, 10.0]),
            record_steps: true,
            record_segments: true,
            motion_tick_ticks: Some(MT),
            step_output: output,
            ..SimOptions::default()
        },
    )
    .unwrap();
    let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    let dev = sim.device(0);
    let x_steps = |o: &SimOutputs| -> usize {
        if timed {
            o.timed_log.iter().filter(|e| e.1 == 0).count()
        } else {
            o.step_log
                .iter()
                .filter(|e| e.1 == 0)
                .map(|e| e.2.unsigned_abs() as usize)
                .sum()
        }
    };
    // Homing (X, Y switches, Z by the eddy probe): the host checks every
    // stop position against its mirror.
    m.home(&[]).unwrap();
    let homed = sim.motor_steps();
    let host: Vec<i64> = m.position().motors.iter().map(|x| x.usteps).collect();
    assert_eq!(homed, host, "homed: device = host mirror");
    // Constant speed: X by 150 mm at 100 mm/s (8 000 steps/s, 0.8 steps
    // per 100 us tick).
    m.move_to([Some(30.0), Some(100.0), Some(10.0)], 100.0)
        .unwrap();
    m.clock().sleep(std::time::Duration::from_millis(50));
    let a = x_steps(&dev.outputs());
    m.move_to([Some(180.0), None, None], 100.0).unwrap();
    m.clock().sleep(std::time::Duration::from_millis(50));
    let b = x_steps(&dev.outputs());
    let third = (b - a) / 3;
    let cruise = (a + third, b - third);
    // A real print fragment.
    let prog = generate(&TestPrint {
        layers: 1,
        centre: [120.0, 120.0],
        radius: 8.0,
        chord,
        heat: Some(Heat {
            bed: 50.0,
            hotend: 200.0,
        }),
    });
    let prog: String = prog
        .lines()
        .filter(|l| *l != "M84")
        .map(|l| format!("{l}\n"))
        .collect();
    let mut it = Interpreter::default();
    let stats = it.run_timed(&m, prog.as_bytes(), |_| {});
    assert_eq!(stats.error, None);
    assert_eq!(m.state(), State::Ready);
    assert_eq!(m.motion_stats().last_fault, None);
    m.clock().sleep(std::time::Duration::from_millis(50));
    // Bit-exact positions: simulated motors = host mirror = targets.
    let final_steps = sim.motor_steps();
    let host: Vec<i64> = m.position().motors.iter().map(|x| x.usteps).collect();
    assert_eq!(final_steps, host);
    let q = m.queued_pose().unwrap();
    let want = m.motor_targets([q[0], q[1], q[2]]).unwrap();
    assert_eq!(&host[..3], &want[..3]);
    let out = dev.outputs();
    let cubics = out.segment_log.iter().filter(|e| e.2.d3 != 0).count();
    m.shutdown().unwrap();
    drop(m);
    sim.stop();
    Outcome {
        out,
        cubics,
        cruise,
        homed,
        final_steps,
    }
}

fn x_at(st: &kiseki_motion_eval::State, u: f64) -> f64 {
    let q = ONE as f64;
    let p = st.position as f64 / q;
    let (d1, d2, d3) = (st.d1 as f64 / q, st.d2 as f64 / q, st.d3 as f64 / q);
    p + u * d1 + u * (u - 1.0) / 2.0 * d2 + u * (u - 1.0) * (u - 2.0) / 6.0 * d3
}
pub(super) fn v_at(st: &kiseki_motion_eval::State, u: f64) -> f64 {
    let q = ONE as f64;
    let (d1, d2, d3) = (st.d1 as f64 / q, st.d2 as f64 / q, st.d3 as f64 / q);
    d1 + (u - 0.5) * d2 + (3.0 * u * u - 6.0 * u + 2.0) / 6.0 * d3
}
pub(super) fn ideal_u(st: &kiseki_motion_eval::State, dir: i8, i: u32) -> f64 {
    let w = (st.position >> FRAC_BITS) as f64;
    let target = if dir > 0 {
        w + f64::from(i)
    } else {
        w - f64::from(i) + 1.0
    };
    let (mut lo, mut hi) = (0.0f64, 1.0f64);
    for _ in 0..60 {
        let mid = 0.5 * (lo + hi);
        let r = if dir > 0 {
            x_at(st, mid) >= target
        } else {
            x_at(st, mid) < target
        };
        if r { hi = mid } else { lo = mid }
    }
    hi
}

/// Worst |interval - ideal| over the X cruise, device ticks.
fn cruise_spread(times: &[u32], cruise: (usize, usize)) -> (f64, f64) {
    let ideal = 10_000_000.0 / 8_000.0;
    let mut worst = 0f64;
    for w in times[cruise.0..cruise.1].windows(2) {
        let d = f64::from(w[1].wrapping_sub(w[0]));
        worst = worst.max((d - ideal).abs());
    }
    (worst, ideal)
}

const TIMED: SimStepOutput = SimStepOutput::PreciseInterrupt(SimTimedSpec::G0);

/// The timed invariants of a finished scenario.
pub(super) fn check_timed(t: &Outcome, late: u32) -> f64 {
    let o = &t.out;
    assert_eq!(o.discarded_steps, 0);
    let stats = o.timed_stats.unwrap();
    println!("timed stats: {stats:?}");
    // Per motor: the k-th step on the pins is the k-th step the evaluator
    // counted (count exact), in its own sample's window, in its direction,
    // within the chord bound of the ideal cubic.
    let mut worst = 0f64;
    let mut worst_fast = 0f64;
    let mut checked = 0u64;
    for motor in 0..4u8 {
        let pins: Vec<_> = o.timed_log.iter().filter(|e| e.1 == motor).collect();
        let mut ideal = Vec::new();
        let mut last_dir = 0i8;
        for &(at, mo, n, st) in &o.sample_log {
            if mo != motor {
                continue;
            }
            let dir = n.signum() as i8;
            let rev = last_dir != 0 && last_dir != dir;
            last_dir = dir;
            for i in 1..=n.unsigned_abs() {
                ideal.push((at, dir, st, i, rev));
            }
        }
        assert_eq!(pins.len(), ideal.len(), "motor {motor}: count");
        let total: i64 = pins.iter().map(|e| i64::from(e.2)).sum();
        assert_eq!(total, t.final_steps[usize::from(motor)]);
        for (p, &(at, dir, st, i, rev)) in pins.iter().zip(&ideal) {
            assert_eq!(p.2, dir, "motor {motor}: direction");
            let rel = p.0.wrapping_sub(at) as i32;
            // The window's end is included: a crossing at u = 1 (the chord
            // reaches the integer exactly at the sample's end, or the
            // rounded-up first crossing is clamped there, `Recip::first`)
            // is played at the end instant (seen at 5 kHz). Which sample
            // owns that step is decided by the evaluator's integer count,
            // not by this window, and the bit-exact position check above
            // fails on a doubled or lost step, so the inclusive end hides
            // neither.
            let window = (if rev { 2 * MT } else { MT } + late) as i32;
            assert!(
                rel >= -(SLOT as i32) && rel <= window,
                "motor {motor}: step at {} outside its window at {at}",
                p.0
            );
            let u = ideal_u(&st, dir, i);
            let v = v_at(&st, u).abs();
            let (v0, v1) = (v_at(&st, 0.0), v_at(&st, 1.0));
            if v0 * v1 <= 0.0 || v < 0.02 || rev {
                continue;
            }
            let q = ONE as f64;
            let pos =
                (st.d2 as f64 / q).abs() / 8.0 + 0.0642 * (st.d3 as f64 / q).abs() + 2f64.powi(-22);
            let vmin = v.min(v0.abs()).min(v1.abs());
            // A late handler's entry is late by `late`; the steps it then
            // spins for are on time: anywhere in between.
            let raw = (f64::from(rel) - u * f64::from(MT)) / f64::from(SLOT);
            let l = f64::from(late) / f64::from(SLOT);
            let err = if raw > l {
                raw - l
            } else if raw > 0.0 {
                0.0
            } else {
                raw
            };
            // In 1 us units: the chord bound, one unit (the group window,
            // the counter, the least-period clamp at sample boundaries)
            // and the reciprocal tolerance (2^-12 of the tick).
            // (Slots per motion tick: `MT / SLOT`.)
            let per = f64::from(MT / SLOT);
            let bound = 1.05 * pos / vmin * per + 2.0 + per * 2f64.powi(-12);
            assert!(
                err.abs() <= bound,
                "motor {motor}: error {err} slots above {bound}"
            );
            worst = worst.max(err.abs());
            if vmin >= 1.0 {
                worst_fast = worst_fast.max(err.abs());
            }
            checked += 1;
        }
    }
    println!(
        "timed: {checked} steps checked, worst |error| {worst:.3} slots ({worst_fast:.3} at >= 1 step/tick)"
    );
    assert!(checked > 10_000);
    // Uniform intervals at constant speed: within one slot of the ideal.
    let xs: Vec<u32> = o
        .timed_log
        .iter()
        .filter(|e| e.1 == 0)
        .map(|e| e.0)
        .collect();
    let (spread, ideal) = cruise_spread(&xs, t.cruise);
    println!("timed: X cruise intervals within {spread} ticks of {ideal} (slot {SLOT})");
    assert!(spread <= f64::from(SLOT) + 1e-9);
    ideal
}

#[test]
fn timed_steps_end_to_end_at_5_khz() {
    let t = scenario(TIMED);
    let ideal = check_timed(&t, 0);

    // The burst back end on the same scenario: positions identical where
    // the host compares them; intervals are whole ticks.
    let b = scenario(SimStepOutput::Burst);
    // Homing stops where the simulated switch saw the motor (the timed
    // simulator counts a step when the handler plays it, up to one tick
    // before its time): the stop may differ by a microstep; every move after it
    // is identical.
    for i in 0..4 {
        assert!(
            (b.homed[i] - t.homed[i]).abs() <= 1,
            "homed {:?} {:?}",
            b.homed,
            t.homed
        );
        assert_eq!(b.final_steps[i] - b.homed[i], t.final_steps[i] - t.homed[i]);
    }
    let mut bx = Vec::new();
    for &(tick, motor, n) in &b.out.step_log {
        if motor == 0 {
            for _ in 0..n.unsigned_abs() {
                bx.push(tick);
            }
        }
    }
    let (bspread, _) = cruise_spread(&bx, b.cruise);
    println!(
        "burst: X cruise intervals within {bspread} ticks of {ideal}; homed burst {:?} timed {:?}",
        b.homed, t.homed
    );
    assert!(bspread >= f64::from(MT) / 2.0);
}

/// A dense print fragment (0.1 mm chords: the fit sends cubic segments) on
/// the timed back end: positions bit-exact (checked in the scenario), every
/// step in its sample's window and within the chord bound of the ideal
/// cubic, none lost.
#[test]
fn timed_steps_of_cubic_segments_are_bit_exact() {
    let t = scenario_with(TIMED, 0.1);
    println!("cubic segments received: {}", t.cubics);
    assert!(t.cubics > 50, "{} cubic segments", t.cubics);
    let _ = check_timed(&t, 0);
    let st = t.out.timed_stats.unwrap();
    assert_eq!((st.fill.lost, st.fill.held), (0, 0), "{st:?}");
}

/// The same scenario with every event interrupt entry 20 us late (an
/// interrupt held off throughout): the pins carry every step, in its
/// window shifted by the lateness, within the bound, nothing lost.
#[test]
fn timed_steps_with_a_late_handler() {
    let t = scenario(SimStepOutput::PreciseInterrupt(SimTimedSpec {
        handler_late: Some(200),
        ..SimTimedSpec::G0
    }));
    let _ = check_timed(&t, 200);
    let st = t.out.timed_stats.unwrap();
    assert_eq!((st.fill.lost, st.fill.held), (0, 0), "{st:?}");
}

/// A halt mid-move on the timed back end (stop semantics DECIDED 2026-11-29): the
/// steps already placed play out (none dropped), so the pins end where
/// the device reports the motors, with an on-time player.
#[test]
fn halt_lets_pending_timed_steps_play_out() {
    halt_plays_out(SimStepOutput::PreciseInterrupt(SimTimedSpec::G0), 9);
}

/// [`halt_lets_pending_timed_steps_play_out`] on `output`.
pub(super) fn halt_plays_out(output: SimStepOutput, seed: u64) {
    let cfg = config();
    let (sim, links) = SimPrinter::spawn(
        &cfg,
        &SimOptions {
            clock: Some(kiseki_time::World::new(seed)),
            start: Some([150.0, 150.0, 10.0]),
            record_steps: true,
            motion_tick_ticks: Some(MT),
            step_output: output,
            ..SimOptions::default()
        },
    )
    .unwrap();
    let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    m.home(&[]).unwrap();
    let r = std::thread::scope(|s| {
        let h = m
            .clock()
            .spawn_scoped(s, "op", || {
                m.move_to([Some(200.0), Some(200.0), None], 150.0)
            })
            .unwrap();
        m.clock().sleep(std::time::Duration::from_millis(300));
        m.halt("test");
        h.join().unwrap()
    });
    assert!(r.is_err());
    m.clock().sleep(std::time::Duration::from_millis(50));
    let o = sim.device(0).outputs();
    assert_eq!(o.discarded_steps, 0, "an ordinary halt drops nothing");
    // Pins = every step the evaluator counted = the device's position.
    let counted: u64 = o
        .sample_log
        .iter()
        .map(|s| u64::from(s.2.unsigned_abs()))
        .sum();
    assert_eq!(o.timed_log.len() as u64, counted);
    // Per motor the pins' net travel is the evaluator's (the position the
    // device reports): no lead of the report over the motor.
    for mo in 0..4u8 {
        let eval: i64 = o
            .sample_log
            .iter()
            .filter(|s| s.1 == mo)
            .map(|s| i64::from(s.2))
            .sum();
        let pins: i64 = o
            .timed_log
            .iter()
            .filter(|e| e.1 == mo)
            .map(|e| i64::from(e.2))
            .sum();
        assert_eq!(pins, eval, "motor {mo}: pins = reported position");
    }
    drop(m);
    sim.stop();
}

/// The motion interrupt's overrun guard trips mid-move (a lock-out: the
/// firmware no longer trusts itself): the steps not yet on the pins are
/// dropped and counted; pins + dropped = every step counted.
#[test]
fn lock_out_drops_pending_timed_steps() {
    lock_out_drops(
        SimStepOutput::PreciseInterrupt(SimTimedSpec {
            handler_late: Some(100),
            ..SimTimedSpec::G0
        }),
        11,
    );
}

/// [`lock_out_drops_pending_timed_steps`] on `output`.
pub(super) fn lock_out_drops(output: SimStepOutput, seed: u64) {
    let cfg = config();
    let (sim, links) = SimPrinter::spawn(
        &cfg,
        &SimOptions {
            clock: Some(kiseki_time::World::new(seed)),
            start: Some([150.0, 150.0, 10.0]),
            record_steps: true,
            motion_tick_ticks: Some(MT),
            step_output: output,
            ..SimOptions::default()
        },
    )
    .unwrap();
    let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    m.home(&[]).unwrap();
    let r = std::thread::scope(|s| {
        let h = m
            .clock()
            .spawn_scoped(s, "op", || {
                m.move_to([Some(200.0), Some(200.0), None], 150.0)
            })
            .unwrap();
        m.clock().sleep(std::time::Duration::from_millis(300));
        sim.device(0).inject_tick_overrun();
        h.join().unwrap()
    });
    assert!(r.is_err());
    m.clock().sleep(std::time::Duration::from_millis(50));
    let o = sim.device(0).outputs();
    assert!(o.discarded_steps > 0, "a lock-out drops pending steps");
    let counted: u64 = o
        .sample_log
        .iter()
        .map(|s| u64::from(s.2.unsigned_abs()))
        .sum();
    assert_eq!(o.timed_log.len() as u64 + o.discarded_steps, counted);
    drop(m);
    sim.stop();
}
