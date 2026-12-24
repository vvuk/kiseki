// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `Machine::positions_at`: where the motors were at past times, against
//! the steps of the simulated devices.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common::*;
use kiseki_config::{Axis, ShaperConfig, ShaperKind};
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::*;
use kiseki_sim::{SimStepOutput, SimTimedSpec};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

fn one(m: &Machine, t: Instant) -> Result<PastPosition, NoPosition> {
    m.positions_at(&[t]).pop().unwrap()
}

/// Every step at the pins of motor `i` since `from` falls between where the
/// history has the motor shortly before and after it: a device gives the
/// steps of a sample in the motion tick that follows. How many.
pub(crate) fn follows_the_pins(m: &Machine, sim: &SimPrinter, i: usize, from: Instant) -> usize {
    m.clock().sleep(ms(200));
    let p = m.position().motors[i].clone();
    let d = m.config().devices.iter().position(|d| d.name == p.device);
    let log = sim.device(d.unwrap()).outputs().timed_log.clone();
    let mut at = p.usteps;
    let (mut times, mut edges) = (Vec::new(), Vec::new());
    for s in log.iter().rev().filter(|s| s.1 == p.index) {
        let n = i64::from(s.2);
        let t = m.with_devices(|d_, _| {
            let c = &d_[d.unwrap()].clock;
            c.instant_at(c.extend_near(s.0, c.host_clock().now()) as f64)
        });
        if t < from {
            break;
        }
        times.extend([t - ms(1) / 4, t + ms(1) / 20]);
        edges.push(if n > 0 { at } else { at + 1 } as f64);
        at -= n;
    }
    let got = m.positions_at(&times);
    for (g, edge) in got.chunks(2).zip(&edges) {
        let [a, b] = [&g[0], &g[1]].map(|g| g.as_ref().unwrap().motors[i].usteps);
        assert!(
            a.min(b) - 0.1 <= *edge && *edge <= a.max(b) + 0.1,
            "{}: {a} {edge} {b}",
            p.stepper
        );
    }
    edges.len()
}

/// Every step any motor made since `from`: the history has the count before
/// it half a motion tick earlier and the count after it half a motion tick
/// later. How many steps, by motor.
pub(crate) fn follows_every_step(m: &Machine, sim: &SimPrinter, from: Instant) -> Vec<usize> {
    m.clock().sleep(ms(200));
    let end = m.position();
    let mut seen = Vec::new();
    for (i, p) in end.motors.iter().enumerate() {
        let d = m.config().devices.iter().position(|d| d.name == p.device);
        let d = d.unwrap();
        let log: Vec<_> = {
            let o = sim.device(d).outputs();
            o.sample_log.iter().map(|s| (s.0, s.1, s.2)).collect()
        };
        let mut at = p.usteps;
        let (mut times, mut want) = (Vec::new(), Vec::new());
        for (tick, _, n) in log.iter().rev().filter(|s| s.1 == p.index && s.2 != 0) {
            let (before, after) = m.with_devices(|d_, _| {
                let c = &d_[d].clock;
                let t = c.extend_near(*tick, c.host_clock().now()) as f64;
                let half = f64::from(d_[d].info.caps.motion_tick_ticks) / 2.0;
                (c.instant_at(t - half), c.instant_at(t + half))
            });
            if before < from {
                break;
            }
            times.extend([after, before]);
            want.extend([at, at - i64::from(*n)]);
            at -= i64::from(*n);
        }
        let got = m.positions_at(&times);
        let off = got
            .iter()
            .zip(&want)
            .filter(|(g, w)| {
                let u = g
                    .as_ref()
                    .unwrap_or_else(|e| panic!("{}: {e:?}", p.stepper));
                u.motors[i].usteps.floor() as i64 != **w
            })
            .count();
        println!("  {}: {} steps, {off} off", p.stepper, times.len() / 2);
        // The clock model at the end puts a tick some us from where it was
        // when the motor ran.
        assert!(off * 50 <= times.len(), "{}: {off} off", p.stepper);
        seen.push(times.len() / 2);
    }
    seen
}

fn recorded(name: &str, start: [f64; 3]) -> (Machine, SimPrinter) {
    let so = SimOptions {
        record_steps: true,
        step_output: SimStepOutput::PreciseRing(SimTimedSpec::H7),
        ..sim_opts(start)
    };
    let mut cfg = config(name);
    // What the simulated step output carries.
    cfg.kinematics.max_velocity = 150.0;
    cfg.axes[2].max_velocity = cfg.axes[2].max_velocity.min(9.0);
    bring_up(&cfg, &so)
}

/// Homing, blocking moves and queued moves with a shaper, pressure advance
/// and corners, on a CoreXY with the extruder on another device.
#[test]
fn it_follows_every_step() {
    let (m, sim) = recorded("trident-manta-ebb36.kdl", [150.0, 150.0, 20.0]);
    let from = m.clock().now();
    m.home(&[]).unwrap();
    m.move_to([Some(100.0), Some(120.0), Some(10.0)], 150.0)
        .unwrap();
    let homed = follows_every_step(&m, &sim, from);
    assert!(homed.iter().filter(|n| **n > 500).count() >= 3, "{homed:?}");
    let sh = Some(ShaperConfig {
        kind: ShaperKind::Mzv,
        frequency: 45.0,
        damping: 0.1,
    });
    m.set_input_shaper(Axis::X, sh).unwrap();
    m.set_input_shaper(Axis::Y, sh).unwrap();
    m.set_pressure_advance(Some(0.05), None).unwrap();
    m.set_extrusion_guard(Arc::new(AllowExtrusion));
    let from = m.clock().now();
    for (x, y, e) in [
        (150.0, 120.0, 1.0),
        (150.0, 170.0, 2.0),
        (100.0, 120.0, 3.0),
    ] {
        m.queue_move([Some(x), Some(y), None], Some(e), 120.0)
            .unwrap();
    }
    m.wait_idle().unwrap();
    let ran = follows_every_step(&m, &sim, from);
    assert!(ran.iter().filter(|n| **n > 100).count() >= 3, "{ran:?}");
    drop(m);
    sim.stop();
}

/// At rest it is `position`, with the epoch and the homed axes of that time:
/// homing again gives old times no new reference.
#[test]
fn a_time_keeps_its_reference() {
    let (m, sim) = recorded("corexy-accel-ebb36.kdl", [150.0, 150.0, 20.0]);
    m.clock().sleep(ms(300));
    let before = m.clock().now();
    m.clock().sleep(ms(300));
    m.home(&[]).unwrap();
    m.move_to([Some(80.0), Some(90.0), Some(12.0)], 100.0)
        .unwrap();
    let mut seen = Vec::new();
    for _ in 0..2 {
        let (t, p) = (m.clock().now(), m.position());
        seen.push((t, p.clone()));
        m.clock().sleep(ms(300));
        m.home(&[Axis::X]).unwrap();
    }
    assert_eq!(one(&m, before).unwrap().toolhead, [None; 3]);
    for (t, p) in &seen {
        let h = one(&m, *t).unwrap();
        for (a, b) in h.toolhead.iter().zip(p.toolhead) {
            assert!((a.unwrap() - b.unwrap()).abs() < 1e-5, "{h:?} {p:?}");
        }
        for (a, b) in h.motors.iter().zip(&p.motors) {
            assert_eq!(a.usteps.floor() as i64, b.usteps);
            assert_eq!(a.reference_epoch, b.reference_epoch);
        }
    }
    let epoch = |i: usize| seen[i].1.motors[0].reference_epoch;
    assert!(epoch(0) < epoch(1));
    drop(m);
    sim.stop();
}

/// While a move holds the machine, its times are pending and the ones
/// before it are not; a queued move shows as it runs; nothing is said of
/// the future.
#[test]
fn what_is_not_known_yet() {
    let (m, sim) = recorded("corexy-accel-ebb36.kdl", [150.0, 150.0, 20.0]);
    let clk = m.clock().clone();
    let before = clk.now();
    std::thread::scope(|s| {
        let h = clk.spawn_scoped(s, "home", || m.home(&[])).unwrap();
        clk.sleep(ms(1000));
        assert_eq!(one(&m, clk.now()), Err(NoPosition::Pending));
        assert!(one(&m, before).is_ok());
        h.join().unwrap().unwrap();
    });
    assert!(one(&m, before + ms(1000)).is_ok());
    m.move_to([Some(100.0), Some(100.0), None], 100.0).unwrap();
    m.queue_move([Some(160.0), None, None], None, 20.0).unwrap();
    clk.sleep(ms(1500));
    let (t, live) = (clk.now(), m.position().toolhead[0].unwrap());
    let x = one(&m, t).unwrap().toolhead[0].unwrap();
    assert!(
        (x - live).abs() < 0.05 && x > 110.0 && x < 150.0,
        "{x} {live}"
    );
    assert_eq!(one(&m, t + ms(500)), Err(NoPosition::Pending));
    m.wait_idle().unwrap();
    assert!(one(&m, t + ms(500)).unwrap().toolhead[0].unwrap() > x + 5.0);
    drop(m);
    sim.stop();
}

/// A device that halts in a queued move, and one that halts in a homing:
/// what was before is kept, from the halt on nothing is known until the
/// recover, and then it goes on.
#[test]
fn a_fault_leaves_a_gap() {
    for homing in [false, true] {
        let (m, sim) = recorded("corexy-accel-ebb36.kdl", [150.0, 150.0, 20.0]);
        let clk = m.clock().clone();
        m.home(&[]).unwrap();
        m.move_to([Some(100.0), Some(100.0), None], 100.0).unwrap();
        let start = clk.now();
        clk.sleep(ms(500));
        let halted = std::thread::scope(|s| {
            let h = clk.spawn_scoped(s, "move", || {
                if homing {
                    m.home(&[Axis::X]).map(|_| ())
                } else {
                    for i in 0..200 {
                        let x = 101.0 + f64::from(i % 2) + f64::from(i) / 4.0;
                        m.queue_move([Some(x), None, None], None, 20.0)?;
                    }
                    m.wait_idle()
                }
            });
            clk.sleep(if homing { ms(300) } else { ms(8000) });
            sim.device(0).halt_device();
            let t = clk.now();
            assert!(h.unwrap().join().unwrap().is_err());
            t
        });
        assert!(matches!(m.state(), State::Faulted(_)));
        let failed = clk.now();
        clk.sleep(ms(1000));
        assert!(one(&m, start + ms(100)).is_ok());
        if !homing {
            // Up to what the device had reported as completed.
            let p = one(&m, halted - ms(4000)).unwrap();
            assert!(p.toolhead[0].unwrap() > 102.0, "{p:?}");
        }
        // A triggered move still finds where its device stopped it: that is
        // known until the machine faults.
        let gap = if homing { failed } else { halted };
        for after in [ms(1), ms(100), ms(900)] {
            assert_eq!(one(&m, gap + after), Err(NoPosition::Gap), "{homing}");
        }
        m.recover().unwrap();
        assert_eq!(one(&m, gap + ms(1)), Err(NoPosition::Gap));
        assert_eq!(one(&m, start), Err(NoPosition::Old));
        clk.sleep(ms(100));
        let from = clk.now();
        assert_eq!(one(&m, from).unwrap().toolhead, [None; 3]);
        m.home(&[]).unwrap();
        follows_every_step(&m, &sim, from);
        drop(m);
        sim.stop();
    }
}

/// A homing whose steps came late was not where its ticks say.
#[test]
fn a_late_triggered_move_is_a_gap() {
    for late in [false, true] {
        let (m, sim) = recorded("corexy-accel-ebb36.kdl", [150.0, 150.0, 20.0]);
        m.home(&[]).unwrap();
        m.move_to([Some(100.0), Some(100.0), None], 100.0).unwrap();
        let from = m.clock().now();
        if late {
            let hz = kiseki_sim::SIM_TICK_HZ;
            sim.device(0).starve_motion(hz / 10, hz / 50);
        }
        m.home(&[Axis::X]).unwrap();
        sim.device(0).starve_motion(0, 0);
        m.clock().sleep(ms(100));
        let n = (m.clock().now() - from).as_millis() as u64;
        let times: Vec<_> = (0..n).map(|k| from + ms(k)).collect();
        let got = m.positions_at(&times);
        let gaps = got.iter().filter(|p| **p == Err(NoPosition::Gap)).count();
        println!("  late {late}: {gaps} of {n} ms");
        // The approach is most of a homing from the middle.
        assert!(if late {
            gaps * 2 > n as usize
        } else {
            gaps == 0
        });
        assert!(got.iter().all(|p| p.is_ok() || *p == Err(NoPosition::Gap)));
        assert!(got.last().unwrap().is_ok());
        drop(m);
        sim.stop();
    }
}

/// It ends two minutes ago.
#[test]
fn it_forgets() {
    let (m, sim) = recorded("corexy-accel-ebb36.kdl", [150.0, 150.0, 20.0]);
    m.home(&[]).unwrap();
    let t = m.clock().now();
    m.clock().sleep(Duration::from_secs(110));
    assert!(one(&m, t).is_ok());
    m.clock().sleep(Duration::from_secs(11));
    let now = m.clock().now();
    assert_eq!(
        m.positions_at(&[t, now])
            .iter()
            .map(|p| p.is_ok())
            .collect::<Vec<_>>(),
        [false, true]
    );
    assert_eq!(one(&m, t), Err(NoPosition::Old));
    drop(m);
    sim.stop();
}
