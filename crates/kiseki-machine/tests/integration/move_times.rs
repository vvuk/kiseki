// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Handles of moves: their times, and what the constant part says of every
//! motor, against the steps of the simulated devices.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common::*;
use kiseki_config::{Axis, ShaperConfig, ShaperKind};
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::*;
use std::time::{Duration, Instant};

fn rig(epochs_above: u64) -> (Machine, SimPrinter) {
    let cfg = config("corexy-accel-ebb36.kdl");
    let so = SimOptions {
        record_steps: true,
        ..sim_opts([150.0, 150.0, 20.0])
    };
    let (sim, links) = SimPrinter::spawn(&cfg, &so).unwrap();
    let mo = MachineOptions {
        epochs_above,
        ..MachineOptions::default()
    };
    let m = Machine::start(cfg, links, mo).unwrap();
    m.enable().unwrap();
    m.home(&[]).unwrap();
    m.queue_move([Some(100.0), Some(150.0), Some(20.0)], None, 100.0)
        .unwrap();
    m.wait_idle().unwrap();
    (m, sim)
}

/// `a - b`, s.
fn s(a: Instant, b: Instant) -> f64 {
    if a >= b {
        (a - b).as_secs_f64()
    } else {
        -(b - a).as_secs_f64()
    }
}

/// The moves of `f` in one handle, run to their end.
pub(crate) fn handle(m: &Machine, f: impl FnOnce()) -> MoveTimes {
    let id = m.moves_begin();
    f();
    assert!(m.moves_end(id, true));
    m.wait_idle().unwrap();
    m.moves_times(id).unwrap().unwrap()
}

/// Every motor that steps in the constant part of `t`, the last handle that
/// ran, is where the part says it is. How many are checked, and the worst
/// mean distance, microsteps.
pub(crate) fn motors_follow(m: &Machine, sim: &SimPrinter, t: &MoveTimes) -> (usize, f64) {
    let c = t.cruise.as_ref().unwrap();
    m.clock().sleep(Duration::from_millis(200));
    let end = m.position();
    let mut seen = (0, 0.0f64);
    for (p, k) in end.motors.iter().zip(&c.motors) {
        assert_eq!(p.stepper, k.stepper);
        assert_eq!(p.reference_epoch, k.reference_epoch);
        let d = m.config().devices.iter().position(|d| d.name == p.device);
        let d = d.unwrap();
        let steps: Vec<(u32, i64)> = {
            let o = sim.device(d).outputs();
            // Where a device times every step, the steps at its pins.
            let timed = o.timed_log.iter().map(|s| (s.0, s.1, i64::from(s.2)));
            let ticks = o.step_log.iter().map(|s| (s.0, s.1, i64::from(s.2)));
            let mine = |s: &(u32, u8, i64)| s.1 == p.index;
            let log: Vec<_> = if o.timed_log.is_empty() {
                ticks.filter(mine).collect()
            } else {
                timed.filter(mine).collect()
            };
            log.into_iter().map(|s| (s.0, s.2)).collect()
        };
        // Backwards from where it stands now: where each step came from.
        let mut at = p.usteps;
        let mut off = Vec::new();
        for (tick, n) in steps.iter().rev() {
            let when = m.with_devices(|d_, _| {
                let c = &d_[d].clock;
                c.instant_at(c.extend_near(*tick, c.host_clock().now()) as f64)
            });
            if when < c.start {
                break;
            }
            if when < c.end {
                assert_eq!(n.signum() as f64, k.speed.signum(), "{}", p.stepper);
                // Up to `n` it crosses `n`, down to `n` it crosses `n + 1`.
                let edge = if *n > 0 { at } else { at + 1 };
                off.push(edge as f64 - (k.usteps + k.speed * s(when, c.start)));
            }
            at -= n;
        }
        if off.len() < 20 {
            assert!(
                k.speed.abs() * s(c.end, c.start) < 21.0,
                "{k:?} {}",
                off.len()
            );
            continue;
        }
        let mean = off.iter().sum::<f64>() / off.len() as f64;
        let far = off.iter().map(|o| o.abs()).fold(0.0, f64::max);
        println!(
            "  {}: {} steps, off by {mean:.2} (at most {far:.2}) microsteps",
            p.stepper,
            off.len()
        );
        // A device gives the steps of a motion tick together, 0.1 ms.
        let tick = k.speed.abs() * 1e-4;
        assert!(
            mean.abs() < 0.2 + tick && far < 0.5 + tick,
            "{} {mean} {far} {k:?} {} s",
            p.stepper,
            s(c.end, c.start)
        );
        seen = (seen.0 + 1, seen.1.max(mean.abs()));
    }
    seen
}

/// Without a shaper and with each, on X, on a diagonal and with filament:
/// the motors are where the constant part says, and so is the toolhead.
#[test]
fn the_constant_part_says_where_every_motor_is() {
    let sh = |kind| {
        Some(ShaperConfig {
            kind,
            frequency: 45.0,
            damping: 0.1,
        })
    };
    for shaper in [
        None,
        sh(ShaperKind::Zv),
        sh(ShaperKind::Mzv),
        sh(ShaperKind::Zvd),
    ] {
        let (m, sim) = rig(0);
        m.set_input_shaper(Axis::X, shaper).unwrap();
        m.set_input_shaper(Axis::Y, shaper).unwrap();
        for (x, y, v, motors) in [
            (200.0, 150.0, 100.0, 2),
            (150.0, 150.0, 50.0, 2),
            (100.0, 200.0, 60.0, 1),
            (160.0, 170.0, 80.0, 2),
        ] {
            println!("{:?} to {x} {y} at {v}", shaper.map(|s| s.kind));
            let t = handle(&m, || {
                m.queue_move([Some(x), Some(y), None], None, v).unwrap();
            });
            let (n, _) = motors_follow(&m, &sim, &t);
            assert_eq!(n, motors);
            // The toolhead has as far to go as the motor.
            let c = t.cruise.unwrap();
            let end = m.position();
            let a = end
                .motors
                .iter()
                .position(|p| p.stepper == c.motors[0].stepper);
            let k = &c.motors[0];
            if n == 2 {
                let left = (end.motors[a.unwrap()].usteps as f64 + 0.5 - k.usteps) / k.speed;
                let path = ((x - c.pose[0]).powi(2) + (y - c.pose[1]).powi(2)).sqrt();
                assert!((path / c.speed - left).abs() < 2e-4, "{path} {left} {c:?}");
            }
            assert!((c.pose[2] - 20.0).abs() < 1e-6);
        }
    }
}

/// Round a corner at speed, and along an arc in short lines, the motors do
/// not run at a constant speed: the part is one of the lines. Pieces of one
/// line are one part.
#[test]
fn a_corner_or_an_arc_is_no_constant_part() {
    let (m, sim) = rig(0);
    let t = handle(&m, || {
        m.queue_move([Some(110.0), None, None], None, 4.0).unwrap();
        m.queue_move([None, Some(140.0), None], None, 4.0).unwrap();
    });
    let c = t.cruise.as_ref().unwrap();
    assert!(s(c.end, c.start) < 2.6, "{c:?}");
    motors_follow(&m, &sim, &t);
    let t = handle(&m, || {
        for i in 1..=100 {
            let a = f64::from(i) / 100.0 * std::f64::consts::TAU;
            let to = [Some(90.0 + 20.0 * a.cos()), Some(140.0 + 20.0 * a.sin())];
            m.queue_move([to[0], to[1], None], None, 20.0).unwrap();
        }
    });
    let c = t.cruise.as_ref().unwrap();
    assert!(s(c.end, c.start) < 0.1, "{c:?}");
    let t = handle(&m, || {
        for i in 1..=10 {
            let x = 110.0 + 5.0 * f64::from(i);
            m.queue_move([Some(x), None, None], None, 20.0).unwrap();
        }
    });
    let c = t.cruise.as_ref().unwrap();
    assert!(s(c.end, c.start) > 2.3, "{c:?}");
    motors_follow(&m, &sim, &t);
}

/// A dwell is no move: the times of the moves about it come as soon as they
/// are committed, and nothing was cut short. Alone it leaves no handle.
#[test]
fn a_dwell_in_a_handle_changes_nothing() {
    let (m, sim) = rig(0);
    let id = m.moves_begin();
    m.queue_move([Some(110.0), None, None], None, 50.0).unwrap();
    m.queue_dwell(Duration::from_millis(200)).unwrap();
    m.queue_move([Some(120.0), None, None], None, 50.0).unwrap();
    assert!(m.moves_end(id, true));
    let after = m.moves_begin();
    for i in 0..10 {
        let x = if i % 2 == 0 { 170.0 } else { 120.0 };
        m.queue_move([Some(x), None, None], None, 50.0).unwrap();
    }
    assert!(m.moves_end(after, true));
    sim.clock().sleep(Duration::from_millis(1500));
    let t = m
        .moves_times(id)
        .unwrap()
        .expect("known before the queue is empty");
    assert!(!t.cut_short && t.end > t.start);
    assert_eq!(m.moves_times(after), Some(None));
    m.wait_idle().unwrap();
    assert_eq!(m.moves_times(id), Some(Some(t)));
    let id = m.moves_begin();
    m.queue_dwell(Duration::from_millis(200)).unwrap();
    assert!(!m.moves_end(id, true));
}

/// No handle of a machine is one of the machine before it.
#[test]
fn handles_do_not_come_back() {
    let (m, _sim) = rig(1 << 32);
    let id = m.moves_begin();
    m.queue_move([Some(110.0), None, None], None, 50.0).unwrap();
    m.moves_end(id, true);
    assert!(id > 1 << 32);
    assert_eq!(m.moves_times(id - (1 << 32)), None);
}
