// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Precise-ring step output on the STM32F4 family end to end: the Sovol
//! SV06 ACE (`configs/printers/sovol-sv06-ace.kdl`) with `precise-ring` on
//! its GD32F425 main board (X, Y, Z, Z1 on two STEP ports: the merger's
//! per-port words, the event ring and the player on a simulated counter;
//! the STM32F103 toolhead keeps burst output), at the F4 ring's 10 kHz
//! motion tick with its estimated cost model (`step_event_ring::F4_RING`),
//! in virtual time.
//!
//! Checked: the device reports a 10 kHz tick and the F4 limit; homing (X
//! and Y sensorless: a triggered stop on the ring device; Z on the
//! toolhead's probe: a relayed stop) and moves bit-exact (pins = device =
//! host mirror = targets) and the same as burst; every step once and in
//! its sample's window; a halt plays out; a lock-out drops with an exact
//! count; a host lost mid-move ends the motion with an exact count and
//! the drivers off; a player entered 20 us late throughout loses nothing.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::{Machine, MachineOptions, State};
use kiseki_sim::{SimOutputs, SimStepOutput, SimTimedSpec};

use std::path::{Path, PathBuf};
use std::time::Duration;

/// The F4 ring's 10 kHz motion tick on the simulator's 10 MHz clock.
const MT: u32 = SimTimedSpec::F4_MOTION_TICK_TICKS;
/// The G0 spec: the simulated printer gives its GD32F425 device the F4
/// model (`kiseki_sim::firmware_step_output`).
const RING: SimStepOutput = SimStepOutput::PreciseRing(SimTimedSpec::G0);
/// The main board's motors: X, Y, Z, Z1.
const MOTORS: u8 = 4;
/// The F4 limit for four motors on two STEP ports
/// (`step_event_ring::f4_ring(4, 4, 2)`, ESTIMATED costs).
const LIMIT: u8 = 4;

fn config() -> PrinterConfig {
    let root: PathBuf = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            root.join("configs/printers/sovol-sv06-ace.kdl"),
            &LoadOptions::default(),
        )
        .unwrap(),
    )
}

fn options(seed: u64, output: SimStepOutput) -> SimOptions {
    SimOptions {
        clock: Some(kiseki_time::World::new(seed)),
        start: Some([60.0, 80.0, 20.0]),
        record_steps: true,
        step_output: output,
        ..SimOptions::default()
    }
}

/// The SV06 ACE on the simulator, enabled and homed.
fn sv06(seed: u64, output: SimStepOutput) -> (SimPrinter, Machine) {
    let cfg = config();
    let (sim, links) = SimPrinter::spawn(&cfg, &options(seed, output)).unwrap();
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
    for motor in 0..MOTORS {
        let (pins, eval, n_pins, n_eval) = tallies(o, motor);
        assert_eq!(pins, eval, "motor {motor}: net");
        assert_eq!(n_pins, n_eval, "motor {motor}: count");
        assert_eq!(o.steps[usize::from(motor)], pins, "motor {motor}: outputs");
    }
}

/// Pins + dropped = every evaluated step (a lock-out or a lost host).
fn assert_dropped_exactly(o: &SimOutputs) {
    let (mut pins, mut eval) = (0u64, 0u64);
    for motor in 0..MOTORS {
        let (_, _, p, e) = tallies(o, motor);
        pins += p;
        eval += e;
    }
    assert_eq!(pins + o.discarded_steps, eval);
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

/// Every step on the pins in its own sample's window: not before it by
/// more than a coarse window (the whole tick: the event budget is below
/// a step per motor and port), not after its end by more than a
/// reversal's extra tick plus `late`. The simulator records rising edges
/// only (`kiseki-sim` `timed.rs`), so STEP high and low times, DIR setup
/// and hold and the least period are not checked here: fw-support's
/// player property tests (`step_event_ring` `check_steps`, on the same
/// `RingTiming`, which `f4_player_is_the_h7_player_and_keeps_up_late`
/// asserts equal to the H7's) check them.
fn assert_in_windows(o: &SimOutputs, late: u32) {
    for motor in 0..MOTORS {
        let pins: Vec<_> = o.timed_log.iter().filter(|e| e.1 == motor).collect();
        let mut ideal = Vec::new();
        let mut last = 0i8;
        for &(at, mo, n, _) in &o.sample_log {
            if mo != motor {
                continue;
            }
            let dir = n.signum() as i8;
            let rev = last != 0 && last != dir;
            last = dir;
            for _ in 1..=n.unsigned_abs() {
                ideal.push((at, dir, rev));
            }
        }
        assert_eq!(pins.len(), ideal.len(), "motor {motor}: count");
        for (p, &(at, dir, rev)) in pins.iter().zip(&ideal) {
            assert_eq!(p.2, dir, "motor {motor}: direction");
            let rel = p.0.wrapping_sub(at) as i32;
            let window = (if rev { 2 * MT } else { MT } + late) as i32;
            assert!(
                rel >= -(MT as i32) && rel <= window,
                "motor {motor}: step at {} outside its window at {at}",
                p.0
            );
        }
    }
}

/// The device runs the F4 ring's 10 kHz tick and advertises its limit.
#[test]
fn sv06_ring_runs_at_10_khz_with_the_f4_limit() {
    let cfg = config();
    let (sim, links) = SimPrinter::spawn(&cfg, &options(61, RING)).unwrap();
    let m = Machine::start(cfg, links, MachineOptions::default()).unwrap();
    m.with_devices(|devs, _| {
        let caps = devs[0].info.caps;
        assert_eq!(caps.motion_tick_ticks, MT);
        assert_eq!(caps.max_steps_per_tick, LIMIT);
    });
    drop(m);
    sim.stop();
}

/// Homing (sensorless X and Y stop the ring device; Z stops on the
/// toolhead's probe) and moves up to 300 mm/s: positions bit-exact and
/// the same as burst, every step once and in its window, nothing lost.
#[test]
fn sv06_ring_homes_and_moves_bit_exact() {
    let (sim, m) = sv06(63, RING);
    let dev = sim.device(0);
    let homed = sim.motor_steps();
    assert_eq!(homed, host_steps(&m), "homed: device = host mirror");
    assert_pins_are_the_count(&dev.outputs());
    // 300 mm/s along X (24 000 steps/s, 2.4 per tick), the diagonal at
    // 300 mm/s, Z alone at 10 mm/s (both Z motors).
    m.move_to([Some(20.0), Some(20.0), Some(10.0)], 300.0)
        .unwrap();
    m.move_to([Some(200.0), None, None], 300.0).unwrap();
    m.move_to([Some(20.0), Some(200.0), None], 300.0).unwrap();
    m.move_to([None, None, Some(30.0)], 10.0).unwrap();
    m.move_to([Some(110.0), Some(110.0), Some(5.0)], 150.0)
        .unwrap();
    m.clock().sleep(Duration::from_millis(20));
    assert_eq!(m.state(), State::Ready);
    assert_eq!(m.motion_stats().last_fault, None);
    let fin = sim.motor_steps();
    assert_eq!(fin, host_steps(&m));
    let o = dev.outputs();
    assert_eq!(o.discarded_steps, 0);
    assert_pins_are_the_count(&o);
    assert_in_windows(&o, 0);
    let r = ring_stats(&o);
    assert!(r.dirs > 4);

    // Burst on the same moves: homing within a microstep, every move
    // after it identical.
    let (bsim, bm) = sv06(63, SimStepOutput::Burst);
    let bhomed = bsim.motor_steps();
    for i in 0..usize::from(MOTORS) {
        assert!((bhomed[i] - homed[i]).abs() <= 1, "{bhomed:?} {homed:?}");
    }
    bm.move_to([Some(20.0), Some(20.0), Some(10.0)], 300.0)
        .unwrap();
    bm.move_to([Some(200.0), None, None], 300.0).unwrap();
    bm.move_to([Some(20.0), Some(200.0), None], 300.0).unwrap();
    bm.move_to([None, None, Some(30.0)], 10.0).unwrap();
    bm.move_to([Some(110.0), Some(110.0), Some(5.0)], 150.0)
        .unwrap();
    bm.clock().sleep(Duration::from_millis(20));
    let bfin = bsim.motor_steps();
    for i in 0..usize::from(MOTORS) {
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
                m.move_to([Some(20.0), Some(200.0), None], 250.0)
            })
            .unwrap();
        m.clock().sleep(after);
        act();
        h.join().unwrap().map(|_| ())
    })
}

/// A halt mid-move: the ring's events play out, none dropped.
#[test]
fn sv06_ring_halt_plays_out() {
    let (sim, m) = sv06(65, RING);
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

/// The overrun guard trips mid-move (a lock-out at the 10 kHz tick): the
/// ring's events and the staged entries are dropped; pins + dropped =
/// every step counted.
#[test]
fn sv06_ring_lock_out_drops_exactly() {
    let (sim, m) = sv06(67, RING);
    let dev = sim.device(0);
    let r = during_move(&m, Duration::from_millis(150), || dev.inject_tick_overrun());
    assert!(r.is_err());
    m.clock().sleep(Duration::from_millis(20));
    let o = dev.outputs();
    assert!(o.discarded_steps > 0, "a lock-out mid-move drops steps");
    assert_dropped_exactly(&o);
    drop(m);
    sim.stop();
}

/// The host dies mid-move (its links cut): the device's host-loss timer
/// ends the session, motion stops with every step accounted for (pins +
/// dropped = evaluated) and the drivers off.
#[test]
fn sv06_ring_host_loss_mid_move() {
    use kiseki_machine::sim::Reattach;
    let cfg = config();
    let (sim, links) = SimPrinter::spawn(&cfg, &options(69, RING)).unwrap();
    let mut ports: Vec<Reattach> = links
        .into_iter()
        .map(|l| Reattach::new(l).expect("a virtual link"))
        .collect();
    let links = ports.iter_mut().map(Reattach::link).collect();
    let m = Machine::start(cfg, links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    m.home(&[]).unwrap();
    let clk = sim.clock().clone();
    let dev = sim.device(0);
    std::thread::scope(|s| {
        let h = clk
            .spawn_scoped(s, "op", || {
                m.move_to([Some(20.0), Some(200.0), None], 100.0)
            })
            .unwrap();
        clk.sleep(Duration::from_millis(300));
        assert!(dev.outputs().enabled.iter().any(|e| *e));
        for p in &ports {
            p.sever();
        }
        let _ = h.join().unwrap();
    });
    let before = dev.outputs().timed_log.len();
    // Past the longest host-loss timeout a UART device runs.
    clk.sleep(Duration::from_secs(8));
    let o = dev.outputs();
    assert!(
        !o.enabled.iter().any(|e| *e),
        "the lost session released the drivers"
    );
    assert!(o.timed_log.len() >= before);
    assert_dropped_exactly(&o);
    let _ = clk.spawn_daemon("dead-host-drop", move || drop(m));
    sim.stop();
}

/// Every player entry 20 us late (a player held off throughout): the
/// moves end bit-exact, every step in its window shifted by the
/// lateness, nothing lost.
#[test]
fn sv06_ring_with_a_late_player() {
    let (sim, m) = sv06(
        71,
        SimStepOutput::PreciseRing(SimTimedSpec {
            handler_late: Some(200),
            ..SimTimedSpec::G0
        }),
    );
    let dev = sim.device(0);
    m.move_to([Some(20.0), Some(20.0), None], 250.0).unwrap();
    m.move_to([Some(200.0), Some(200.0), Some(25.0)], 250.0)
        .unwrap();
    m.clock().sleep(Duration::from_millis(20));
    assert_eq!(m.motion_stats().last_fault, None);
    let o = dev.outputs();
    assert_eq!(o.discarded_steps, 0);
    assert_pins_are_the_count(&o);
    assert_eq!(sim.motor_steps(), host_steps(&m));
    assert_in_windows(&o, 200 + MT);
    let _ = ring_stats(&o);
    drop(m);
    sim.stop();
}
