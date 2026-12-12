// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Precise step output by DMA playback end to end
//! (`docs/h7-dma-step-output-proposal.md` section 12, K-645): the Sovol
//! Zero (`configs/printers/sovol-zero.kdl`) with `precise-dma` on its
//! STM32H750 main board (X, Y, Z; the toolhead keeps burst output), the
//! firmware's ring renderer fed by fw-core and a simulated pacer playing
//! one ring word per 1 us slot, in virtual time.
//!
//! Checked: homing (switches and the eddy probe: placed steps play out
//! after the trigger) and moves at the speeds of the proposal's section
//! 10 with positions bit-exact (pins = device = host mirror = targets) and
//! the same as burst; every step once, no slot rule broken on the pins
//! (X's DIR on port D, its STEP on port E), cruise intervals within one
//! slot; a halt plays out; a lock-out, a stopped stream and the dead-man
//! gate drop the unplayed steps with an exact count (nothing on the pins
//! after the gate closed); an idle stall re-arms silently; late ticks
//! within the lead place nothing late, beyond it the late steps are
//! counted and none lost.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::{Machine, MachineOptions, State};
use kiseki_sim::{SimDmaSpec, SimOutputs, SimStepOutput};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// 1 us in the simulator's 10 MHz device ticks.
const SLOT: u32 = SimDmaSpec::SLOT_TICKS;
/// The H7's 20 kHz motion tick on the simulator's clock.
const MT: u32 = 500;
const DMA: SimStepOutput = SimStepOutput::PreciseDma(SimDmaSpec::H7);

fn config() -> PrinterConfig {
    let root: PathBuf = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            root.join("configs/printers/sovol-zero.kdl"),
            &LoadOptions::default(),
        )
        .unwrap(),
    )
}

/// The Zero on the simulator, enabled and homed.
fn zero(seed: u64, output: SimStepOutput) -> (SimPrinter, Machine) {
    let cfg = config();
    let (sim, links) = SimPrinter::spawn(
        &cfg,
        &SimOptions {
            clock: Some(kiseki_time::World::new(seed)),
            start: Some([75.0, 75.0, 10.0]),
            record_steps: true,
            step_output: output,
            ..SimOptions::default()
        },
    )
    .unwrap();
    let m = Machine::start(cfg, links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    m.home(&[]).unwrap();
    (sim, m)
}

fn host_steps(m: &Machine) -> Vec<i64> {
    m.position().motors.iter().map(|x| x.usteps).collect()
}

/// Per main-board motor: steps on the pins (net), steps the evaluator
/// counted (net), steps on the pins (count) and evaluated (count).
fn tallies(o: &SimOutputs, motor: u8) -> (i64, i64, u64, u64) {
    let pins: Vec<_> = o.timed_log.iter().filter(|e| e.1 == motor).collect();
    let samples = o.sample_log.iter().filter(|s| s.1 == motor);
    (
        pins.iter().map(|e| i64::from(e.2)).sum(),
        samples.clone().map(|s| i64::from(s.2)).sum(),
        pins.len() as u64,
        samples.map(|s| u64::from(s.2.unsigned_abs())).sum(),
    )
}

/// Nothing dropped: the pins carry exactly what the evaluator counted.
fn assert_pins_are_the_count(o: &SimOutputs) {
    for motor in 0..3 {
        let (pins, eval, n_pins, n_eval) = tallies(o, motor);
        assert_eq!(pins, eval, "motor {motor}: net");
        assert_eq!(n_pins, n_eval, "motor {motor}: count");
        assert_eq!(o.steps[usize::from(motor)], pins, "motor {motor}: outputs");
    }
}

/// Worst |interval - ideal| (device ticks) over the middle third of the
/// steps of `motor` between log entries `from..to`.
fn cruise_spread(o: &SimOutputs, motor: u8, from: usize, to: usize, ideal: f64) -> f64 {
    let t: Vec<u32> = o.timed_log[from..to]
        .iter()
        .filter(|e| e.1 == motor)
        .map(|e| e.0)
        .collect();
    let third = t.len() / 3;
    t[third..t.len() - third]
        .windows(2)
        .map(|w| (f64::from(w[1].wrapping_sub(w[0])) - ideal).abs())
        .fold(0.0, f64::max)
}

/// Homing and moves at the section 10 speeds: positions bit-exact and the
/// same as burst, every step once, no slot rule broken, cruise intervals
/// within one slot.
#[test]
fn zero_homes_and_moves_bit_exact() {
    let (sim, m) = zero(21, DMA);
    let dev = sim.device(0);
    let homed = sim.motor_steps();
    assert_eq!(homed, host_steps(&m), "homed: device = host mirror");
    let o = dev.outputs();
    // Triggered stops (both switches, the eddy probe): every step the
    // evaluator counted reached the pins, nothing dropped.
    assert_pins_are_the_count(&o);
    assert_eq!(o.discarded_steps, 0);
    // 100 mm/s along X (CoreXY: both belts at 32 000 steps/s, 1.6 per
    // tick), then 300 mm/s along X (4.8 per tick), then the diagonal at
    // 300 mm/s (one belt at 135 800 steps/s, 6.8 per tick).
    m.move_to([Some(10.0), Some(75.0), Some(10.0)], 100.0)
        .unwrap();
    m.clock().sleep(Duration::from_millis(20));
    let a = dev.outputs().timed_log.len();
    m.move_to([Some(140.0), None, None], 100.0).unwrap();
    m.clock().sleep(Duration::from_millis(20));
    let b = dev.outputs().timed_log.len();
    m.move_to([Some(10.0), None, None], 300.0).unwrap();
    m.clock().sleep(Duration::from_millis(20));
    m.move_to([Some(10.0), Some(10.0), None], 300.0).unwrap();
    m.move_to([Some(140.0), Some(140.0), Some(20.0)], 300.0)
        .unwrap();
    // Z alone at its 20 mm/s (16 000 steps/s).
    m.move_to([None, None, Some(5.0)], 20.0).unwrap();
    m.clock().sleep(Duration::from_millis(20));
    assert_eq!(m.state(), State::Ready);
    assert_eq!(m.motion_stats().last_fault, None);
    let fin = sim.motor_steps();
    assert_eq!(fin, host_steps(&m));
    let q = m.queued_pose().unwrap();
    let want = m.motor_targets([q[0], q[1], q[2]]).unwrap();
    assert_eq!(&fin[..3], &want[..3]);
    let o = dev.outputs();
    assert_pins_are_the_count(&o);
    let st = o.dma_stats.unwrap();
    println!("precise-dma stats: {st:?}");
    assert_eq!(st.violations, 0, "{st:?}");
    assert_eq!((st.ring.lost, st.ring.late, st.ring.dropped), (0, 0, 0));
    assert_eq!((st.gate_trips, st.stream_stops), (0, 0));
    assert!(st.ring.dir_changes > 4);
    assert!(st.ring.ahead_max < 512 - 200 - 2);
    // 100 mm/s along X: 32 000 steps/s per belt, 312.5 ticks apart.
    let spread = cruise_spread(&o, 0, a, b, 312.5);
    println!("X cruise at 100 mm/s: intervals within {spread} ticks of 312.5");
    assert!(spread <= f64::from(SLOT));

    // The same on burst output: homing ends within a microstep, every
    // move after it is identical.
    let (bsim, bm) = zero(21, SimStepOutput::Burst);
    let bhomed = bsim.motor_steps();
    for i in 0..3 {
        assert!((bhomed[i] - homed[i]).abs() <= 1, "{bhomed:?} {homed:?}");
    }
    bm.move_to([Some(10.0), Some(75.0), Some(10.0)], 100.0)
        .unwrap();
    bm.move_to([Some(140.0), None, None], 100.0).unwrap();
    bm.move_to([Some(10.0), None, None], 300.0).unwrap();
    bm.move_to([Some(10.0), Some(10.0), None], 300.0).unwrap();
    bm.move_to([Some(140.0), Some(140.0), Some(20.0)], 300.0)
        .unwrap();
    bm.move_to([None, None, Some(5.0)], 20.0).unwrap();
    bm.clock().sleep(Duration::from_millis(20));
    let bfin = bsim.motor_steps();
    for i in 0..3 {
        assert_eq!(bfin[i] - bhomed[i], fin[i] - homed[i], "motor {i}");
    }
    drop((m, bm));
    sim.stop();
    bsim.stop();
}

/// Spawn the machine, start a long fast move on another thread, run `act`
/// after `after`, and return the move's result.
fn during_move(
    m: &Machine,
    after: Duration,
    act: impl FnOnce(),
) -> Result<(), kiseki_machine::MachineError> {
    std::thread::scope(|s| {
        let h = m
            .clock()
            .spawn_scoped(s, "op", || {
                m.move_to([Some(140.0), Some(140.0), None], 300.0)
            })
            .unwrap();
        m.clock().sleep(after);
        act();
        h.join().unwrap().map(|_| ())
    })
}

/// A halt mid-move: the placed steps play out, none dropped.
#[test]
fn halt_lets_placed_steps_play_out() {
    let (sim, m) = zero(23, DMA);
    let r = during_move(&m, Duration::from_millis(150), || m.halt("test"));
    assert!(r.is_err());
    m.clock().sleep(Duration::from_millis(20));
    let o = sim.device(0).outputs();
    assert_eq!(o.discarded_steps, 0);
    assert_pins_are_the_count(&o);
    assert_eq!(o.dma_stats.unwrap().violations, 0);
    drop(m);
    sim.stop();
}

/// The unplayed steps of a stop that drops them: pins + dropped = every
/// step the evaluator counted.
fn assert_exact_drop(o: &SimOutputs) {
    let (mut pins, mut eval) = (0u64, 0u64);
    for motor in 0..3 {
        let (_, _, p, e) = tallies(o, motor);
        pins += p;
        eval += e;
    }
    assert_eq!(
        pins + o.discarded_steps,
        eval,
        "pins {pins} dropped {}",
        o.discarded_steps
    );
}

/// The overrun guard trips mid-move (a lock-out): playback stops, the
/// placed steps not played are dropped and counted.
#[test]
fn lock_out_drops_unplayed_steps_exactly() {
    let (sim, m) = zero(25, DMA);
    let dev = sim.device(0);
    let r = during_move(&m, Duration::from_millis(150), || dev.inject_tick_overrun());
    assert!(r.is_err());
    m.clock().sleep(Duration::from_millis(20));
    let o = dev.outputs();
    assert!(
        o.discarded_steps > 0,
        "a lock-out mid-move drops placed steps"
    );
    assert_exact_drop(&o);
    assert_eq!(o.dma_stats.unwrap().ring.dropped as u64, o.discarded_steps);
    drop(m);
    sim.stop();
}

/// The dead-man gate: the motion tick hangs for six ticks mid-move. The
/// pacer stops 4 ticks (200 us) after the last retrigger, nothing reaches
/// the pins after that; the next tick finds motion in flight, drops the
/// rest (exact count) and latches `StepGateClosed`.
#[test]
fn dead_man_gate_trips_mid_move() {
    let (sim, m) = zero(27, DMA);
    let dev = sim.device(0);
    let r = during_move(&m, Duration::from_millis(150), || dev.dma().skip_ticks(6));
    let e = r.unwrap_err();
    println!("move: {e}");
    m.clock().sleep(Duration::from_millis(20));
    let o = dev.outputs();
    let st = o.dma_stats.unwrap();
    println!("precise-dma stats: {st:?}");
    assert_eq!(st.gate_trips, 1);
    assert_eq!(st.skipped_ticks, 6);
    assert_exact_drop(&o);
    // Nothing after the gate closed: the last step on the pins is at or
    // before the last slot played.
    let stop = st.stopped_at.unwrap();
    let last = o.timed_log.iter().map(|e| e.0).max().unwrap();
    assert!(
        (stop.wrapping_sub(last) as i32) >= 0,
        "step at {last} after {stop}"
    );
    let fault = m.motion_stats().last_fault.unwrap_or_default();
    println!("fault: {fault}");
    assert!(
        format!("{e} {fault}").contains("gate closed"),
        "the gate cause is reported: {e} / {fault}"
    );
    // Locked out: playback stays stopped until reset (user decision
    // 2026-12-11), the motion ticks running on arm nothing.
    m.clock().sleep(Duration::from_millis(50));
    let o2 = dev.outputs();
    assert_eq!(
        o2.dma_stats.unwrap().arms,
        st.arms,
        "re-armed after the lock-out"
    );
    assert_eq!(o2.timed_log.len(), o.timed_log.len());
    drop(m);
    sim.stop();
}

/// An idle stall (no motion in flight): the gate trips, playback re-arms
/// silently, and the next moves are exact.
#[test]
fn idle_stall_rearms_silently() {
    let (sim, m) = zero(29, DMA);
    let dev = sim.device(0);
    dev.dma().skip_ticks(8);
    m.clock().sleep(Duration::from_millis(5));
    m.move_to([Some(30.0), Some(100.0), None], 200.0).unwrap();
    m.clock().sleep(Duration::from_millis(20));
    assert_eq!(m.motion_stats().last_fault, None);
    let o = dev.outputs();
    let st = o.dma_stats.unwrap();
    assert_eq!((st.rearms, st.gate_trips), (1, 0), "{st:?}");
    assert_pins_are_the_count(&o);
    assert_eq!(sim.motor_steps(), host_steps(&m));
    drop(m);
    sim.stop();
}

/// A stream stops mid-move, ring E (X STEP) or ring D (X DIR and Y
/// STEP): the next tick's check of every ring finds it, playback stops,
/// the unplayed steps of every ring are dropped and counted.
#[test]
fn stopped_stream_locks_out_with_exact_count() {
    for ring in [0, 1] {
        let (sim, m) = zero(31, DMA);
        let dev = sim.device(0);
        let r = during_move(&m, Duration::from_millis(150), || {
            dev.dma().stop_stream(ring)
        });
        let e = r.unwrap_err();
        m.clock().sleep(Duration::from_millis(20));
        // The stream's port is named (ring 0 is port E, ring 1 port D).
        let fault = m.motion_stats().last_fault.unwrap_or_default();
        let port = ["GPIO port E", "GPIO port D"][ring];
        assert!(
            format!("{e} {fault}").contains(port),
            "ring {ring}: {e} / {fault}"
        );
        let o = dev.outputs();
        let st = o.dma_stats.unwrap();
        assert_eq!(st.stream_stops, 1, "ring {ring}");
        assert!(o.discarded_steps > 0, "ring {ring}");
        assert_exact_drop(&o);
        drop(m);
        sim.stop();
    }
}

/// Every tick 30 us late (within the two-tick lead): nothing late,
/// nothing lost, positions exact. Then one late fill beyond the lead
/// without tripping the gate (two ticks skipped and the third 40 us late,
/// 190 us between fills): late steps counted, none lost, positions exact.
#[test]
fn late_ticks_within_and_beyond_the_lead() {
    let (sim, m) = zero(
        33,
        SimStepOutput::PreciseDma(SimDmaSpec {
            tick_late: 300,
            ..SimDmaSpec::H7
        }),
    );
    let dev = sim.device(0);
    m.move_to([Some(10.0), Some(10.0), None], 300.0).unwrap();
    m.move_to([Some(140.0), Some(140.0), None], 300.0).unwrap();
    m.clock().sleep(Duration::from_millis(20));
    let o = dev.outputs();
    let st = o.dma_stats.unwrap();
    assert_eq!(
        (st.ring.late, st.ring.lost, st.violations),
        (0, 0, 0),
        "{st:?}"
    );
    assert_pins_are_the_count(&o);
    assert_eq!(sim.motor_steps(), host_steps(&m));
    drop(m);
    sim.stop();

    let (sim, m) = zero(35, DMA);
    let dev = sim.device(0);
    let r = during_move(&m, Duration::from_millis(150), || {
        dev.dma().late_tick(400);
        dev.dma().skip_ticks(2);
    });
    r.unwrap();
    m.clock().sleep(Duration::from_millis(20));
    let o = dev.outputs();
    let st = o.dma_stats.unwrap();
    println!("precise-dma stats: {st:?}");
    assert!(st.ring.late > 0, "{st:?}");
    assert_eq!(
        (st.ring.lost, st.gate_trips, st.violations),
        (0, 0, 0),
        "{st:?}"
    );
    assert_eq!(m.motion_stats().last_fault, None);
    assert_pins_are_the_count(&o);
    assert_eq!(sim.motor_steps(), host_steps(&m));
    drop(m);
    sim.stop();
}

/// The motion tick runs at the H7's 20 kHz and the device advertises the
/// precise-dma limit (21 per tick on the Zero's three motors,
/// `step_ring::h7_dma`: the reversal rule (X cross-port) under the cost model's 25).
#[test]
fn zero_main_runs_at_20_khz_with_the_ring_limit() {
    let cfg = config();
    let (sim, links) = SimPrinter::spawn(
        &cfg,
        &SimOptions {
            clock: Some(kiseki_time::World::new(37)),
            start: Some([75.0, 75.0, 10.0]),
            step_output: DMA,
            ..SimOptions::default()
        },
    )
    .unwrap();
    let m = Machine::start(cfg, links, MachineOptions::default()).unwrap();
    m.with_devices(|devs, _| {
        let caps = devs[0].info.caps;
        assert_eq!(caps.motion_tick_ticks, MT);
        assert_eq!(caps.max_steps_per_tick, 21);
    });
    drop(m);
    sim.stop();
}
