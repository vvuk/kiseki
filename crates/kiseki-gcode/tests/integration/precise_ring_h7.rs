// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Precise-ring step output on the STM32H7 end to end
//! (`docs/motion.md` "Precise-ring step output", K-765): the Sovol Zero
//! (`configs/printers/sovol-zero.kdl`) with `precise-ring` on its
//! STM32H750 main board (X, Y, Z on three STEP ports: the merger's
//! per-port words, the event ring and the player on a simulated counter;
//! the toolhead keeps burst output), at the H7 ring's 10 kHz motion tick,
//! in virtual time.
//!
//! Checked: the device reports a 10 kHz tick and the limit 14; homing and
//! moves bit-exact (pins = device = host mirror = targets) and the same as
//! burst; every step once, in its sample's window, and against its ideal
//! time on the sample's cubic at most the coarse window early (beyond the
//! chord's error); cruise intervals within a device tick when not
//! coarsened; a halt plays out; a lock-out drops with an exact count; a
//! player entered 20 us late throughout loses nothing.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::{Machine, MachineOptions, State};
use kiseki_sim::{SimOutputs, SimStepOutput, SimTimedSpec};

use super::timed::{ideal_u, v_at};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The H7 ring's 10 kHz motion tick on the simulator's 10 MHz clock.
const MT: u32 = SimTimedSpec::H7_MOTION_TICK_TICKS;
/// The G0 spec: the simulated printer gives its STM32H7 device the H7
/// model (`kiseki_sim::firmware_step_output`).
const RING: SimStepOutput = SimStepOutput::PreciseRing(SimTimedSpec::G0);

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

/// Per main-board motor: steps on the pins (net), evaluated (net), on the
/// pins (count), evaluated (count).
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

fn assert_pins_are_the_count(o: &SimOutputs) {
    for motor in 0..3 {
        let (pins, eval, n_pins, n_eval) = tallies(o, motor);
        assert_eq!(pins, eval, "motor {motor}: net");
        assert_eq!(n_pins, n_eval, "motor {motor}: count");
        assert_eq!(o.steps[usize::from(motor)], pins, "motor {motor}: outputs");
    }
}

/// The merger's and player's statistics: nothing lost, every pushed step
/// played.
fn ring_stats(o: &SimOutputs) -> kiseki_sim::MergeStats {
    let st = o.timed_stats.unwrap();
    let r = st.ring.expect("precise-ring statistics");
    println!("ring merge {r:?}\nring play {:?}", st.play);
    assert_eq!(r.lost, 0, "{r:?}");
    assert_eq!(st.play.steps, r.steps, "every pushed step played");
    r
}

/// The coarse window (`T / event budget`, 14 events per tick) plus a
/// microsecond, simulator ticks: how early a coarsened step may go.
const EARLY: f64 = (MT / 14 + 10) as f64;

/// Every step on the pins in its own sample's window: not before it by
/// more than [`EARLY`], not after its end by more than a reversal's extra
/// tick plus `late`. And against its ideal time on the sample's cubic
/// (K-765 review finding 5; steps away from a reversal and not crawling,
/// as `timed::check_timed`): not earlier than [`EARLY`] plus the chord's
/// error bound. Returns the worst earliness against the ideal time
/// (simulator ticks; the chord's error included) and the steps so
/// checked.
fn assert_in_windows(o: &SimOutputs, late: u32) -> (f64, u64) {
    let q = kiseki_motion_eval::ONE as f64;
    let (mut worst, mut checked) = (0f64, 0u64);
    for motor in 0..3u8 {
        let pins: Vec<_> = o.timed_log.iter().filter(|e| e.1 == motor).collect();
        let mut ideal = Vec::new();
        let mut last = 0i8;
        for &(at, mo, n, st) in &o.sample_log {
            if mo != motor {
                continue;
            }
            let dir = n.signum() as i8;
            let rev = last != 0 && last != dir;
            last = dir;
            for i in 1..=n.unsigned_abs() {
                ideal.push((at, dir, rev, st, i));
            }
        }
        assert_eq!(pins.len(), ideal.len(), "motor {motor}: count");
        for (p, &(at, dir, rev, st, i)) in pins.iter().zip(&ideal) {
            assert_eq!(p.2, dir, "motor {motor}: direction");
            let rel = p.0.wrapping_sub(at) as i32;
            let window = (if rev { 2 * MT } else { MT } + late) as i32;
            assert!(
                f64::from(rel) >= -EARLY && rel <= window,
                "motor {motor}: step at {} outside its window at {at}",
                p.0
            );
            let u = ideal_u(&st, dir, i);
            let (v, v0, v1) = (v_at(&st, u).abs(), v_at(&st, 0.0), v_at(&st, 1.0));
            if v0 * v1 <= 0.0 || v < 0.02 || rev {
                continue;
            }
            // The chord's position error over the slowest speed of the
            // sample: its time error (as `timed::check_timed`).
            let pos = (st.d2 as f64 / q).abs() / 8.0 + 0.0642 * (st.d3 as f64 / q).abs();
            let chord = 1.05 * pos / v.min(v0.abs()).min(v1.abs()) * f64::from(MT) + 1.0;
            let early = u * f64::from(MT) - f64::from(rel);
            assert!(
                early <= EARLY + chord,
                "motor {motor}: step at {} early against its ideal time by {early} (bound {})",
                p.0,
                EARLY + chord
            );
            worst = worst.max(early);
            checked += 1;
        }
    }
    (worst, checked)
}

/// Interval - ideal (device ticks), in order, over the middle third of the
/// steps of `motor` between log entries `from..to`.
fn cruise_spread(o: &SimOutputs, motor: u8, from: usize, to: usize, ideal: f64) -> Vec<f64> {
    let t: Vec<u32> = o.timed_log[from..to]
        .iter()
        .filter(|e| e.1 == motor)
        .map(|e| e.0)
        .collect();
    let third = t.len() / 3;
    t[third..t.len() - third]
        .windows(2)
        .map(|w| f64::from(w[1].wrapping_sub(w[0])) - ideal)
        .collect()
}

/// The device runs the H7 ring's 10 kHz tick and advertises its limit
/// (`step_event_ring::h7_ring`: 14 per tick on three motors and three
/// STEP ports).
#[test]
fn zero_ring_runs_at_10_khz_with_the_ring_limit() {
    let cfg = config();
    let (sim, links) = SimPrinter::spawn(
        &cfg,
        &SimOptions {
            clock: Some(kiseki_time::World::new(41)),
            start: Some([75.0, 75.0, 10.0]),
            step_output: RING,
            ..SimOptions::default()
        },
    )
    .unwrap();
    let m = Machine::start(cfg, links, MachineOptions::default()).unwrap();
    m.with_devices(|devs, _| {
        let caps = devs[0].info.caps;
        assert_eq!(caps.motion_tick_ticks, MT);
        assert_eq!(caps.max_steps_per_tick, 14);
    });
    drop(m);
    sim.stop();
}

/// Homing and moves up to 300 mm/s: positions bit-exact and the same as
/// burst, every step once and in its window, cruise intervals within a
/// device tick, nothing lost.
#[test]
fn zero_ring_homes_and_moves_bit_exact() {
    let (sim, m) = zero(43, RING);
    let dev = sim.device(0);
    let homed = sim.motor_steps();
    assert_eq!(homed, host_steps(&m), "homed: device = host mirror");
    assert_pins_are_the_count(&dev.outputs());
    // 100 mm/s along X (CoreXY: both belts at 32 000 steps/s, 3.2 per
    // tick), 300 mm/s along X (9.6), the diagonal at 300 mm/s (one belt
    // at 135 800 steps/s, 13.6 per tick), Z alone at 20 mm/s.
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
    assert_eq!(o.discarded_steps, 0);
    assert_pins_are_the_count(&o);
    let (early, checked) = assert_in_windows(&o, 0);
    let r = ring_stats(&o);
    assert!(r.dirs > 4);
    // The 300 mm/s moves coarsen: steps go early against their ideal time,
    // the measure sees it.
    println!(
        "{checked} steps checked against their ideal time; coarsened ticks {}",
        r.coarse
    );
    assert!(r.coarse > 0 && checked > 100_000);
    assert!(early > 10.0, "worst early {early}");
    // 100 mm/s along X: 32 000 steps/s per belt, 312.5 ticks apart, not
    // coarsened (6.4 steps per tick against 14 events).
    let spread = cruise_spread(&o, 0, a, b, 312.5);
    let odd: Vec<(usize, f64)> = spread
        .into_iter()
        .enumerate()
        .filter(|(_, d)| d.abs() > 1.0)
        .collect();
    println!("X cruise at 100 mm/s: intervals over 1 tick off 312.5: {odd:?}; worst early {early}");
    // But for one step, which most seeds of the simulator's clocks have, up
    // to 6.5 ticks (0.65 µs) off: its two intervals, neighbours, one too long
    // and one too short by the same (within the 1 tick of any interval).
    match odd[..] {
        [] => {}
        [(i, x), (j, y)] => {
            assert!(
                j == i + 1 && (x + y).abs() <= 1.0 && x.abs() <= 7.0,
                "{odd:?}"
            );
        }
        _ => panic!("{odd:?}"),
    }

    // Burst on the same moves: homing within a microstep, every move
    // after it identical.
    let (bsim, bm) = zero(43, SimStepOutput::Burst);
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

/// Start a long fast move on another thread, run `act` after `after`,
/// return the move's result.
fn during_move(
    m: &Machine,
    after: Duration,
    act: impl FnOnce(),
) -> Result<(), kiseki_machine::MachineError> {
    std::thread::scope(|s| {
        let h = m
            .clock()
            .spawn_scoped(s, "op", || {
                m.move_to([Some(140.0), Some(140.0), None], 250.0)
            })
            .unwrap();
        m.clock().sleep(after);
        act();
        h.join().unwrap().map(|_| ())
    })
}

/// A halt mid-move: the ring's events play out, none dropped.
#[test]
fn zero_ring_halt_plays_out() {
    let (sim, m) = zero(45, RING);
    let r = during_move(&m, Duration::from_millis(150), || m.halt("test"));
    assert!(r.is_err());
    m.clock().sleep(Duration::from_millis(20));
    let o = sim.device(0).outputs();
    assert_eq!(o.discarded_steps, 0);
    assert_pins_are_the_count(&o);
    let _ = ring_stats(&o);
    drop(m);
    sim.stop();
}

/// The overrun guard trips mid-move (a lock-out): the ring's events and
/// the staged entries are dropped; pins + dropped = every step counted.
#[test]
fn zero_ring_lock_out_drops_exactly() {
    let (sim, m) = zero(47, RING);
    let dev = sim.device(0);
    let r = during_move(&m, Duration::from_millis(150), || dev.inject_tick_overrun());
    assert!(r.is_err());
    m.clock().sleep(Duration::from_millis(20));
    let o = dev.outputs();
    assert!(o.discarded_steps > 0, "a lock-out mid-move drops steps");
    let (mut pins, mut eval) = (0u64, 0u64);
    for motor in 0..3 {
        let (_, _, p, e) = tallies(&o, motor);
        pins += p;
        eval += e;
    }
    assert_eq!(pins + o.discarded_steps, eval);
    drop(m);
    sim.stop();
}

/// Every player entry 20 us late (a player held off throughout): the
/// moves end bit-exact, every step in its window shifted by the
/// lateness, nothing lost.
#[test]
fn zero_ring_with_a_late_player() {
    let (sim, m) = zero(
        49,
        SimStepOutput::PreciseRing(SimTimedSpec {
            handler_late: Some(200),
            ..SimTimedSpec::G0
        }),
    );
    let dev = sim.device(0);
    m.move_to([Some(10.0), Some(10.0), None], 250.0).unwrap();
    m.move_to([Some(140.0), Some(140.0), Some(20.0)], 250.0)
        .unwrap();
    m.clock().sleep(Duration::from_millis(20));
    assert_eq!(m.motion_stats().last_fault, None);
    let o = dev.outputs();
    assert_eq!(o.discarded_steps, 0);
    assert_pins_are_the_count(&o);
    assert_eq!(sim.motor_steps(), host_steps(&m));
    let _ = assert_in_windows(&o, 200 + MT);
    let _ = ring_stats(&o);
    drop(m);
    sim.stop();
}
