// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Determinism of the virtual-time simulation: the same scenario (homing
//! with a relayed sensor, moves, a device vanishing mid-move, recovery) run
//! twice in one process and once more with random real-time yields and
//! sleeps injected at every hand-off between threads gives bit-identical
//! traces: every device's step samples with their ticks, trigger ticks and
//! relay records, clock models, reports and final positions.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common;

use common::*;
use std::time::{Duration, Instant};

fn scenario(seed: u64, perturb: Option<u64>) -> Vec<String> {
    let cfg = config("corexy-4z-ebb36.kdl");
    let mut so = sim_opts([280.0, 270.0, 6.0]);
    so.record_steps = true;
    so.jitter = vec![Duration::from_micros(40)];
    so.seed = seed;
    let clock = so.clock.clone().unwrap();
    let world = clock.world().unwrap().clone();
    world.set_perturbation(perturb);
    let epoch = world.instant(0);
    let t = |i: Instant| i.saturating_duration_since(epoch);
    let mut trace = Vec::new();
    let (m, sim) = bring_up(&cfg, &so);
    // Homing: X/Y on mainboard endstops, Z on the toolhead's (relayed).
    for r in m.home(&[]).unwrap() {
        trace.push(format!("home {r:?}"));
    }
    for p in [[100.0, 120.0, 5.0], [200.0, 60.0, 8.0], [150.0, 150.0, 3.0]] {
        let r = m.move_to(p.map(Some), 120.0).unwrap();
        trace.push(format!(
            "move {} {} at {:?} {:?} {:?}",
            r.distance,
            r.duration,
            t(r.start_at),
            r.motors,
            r.start_uncertainty
        ));
    }
    // Fault injection: the toolhead vanishes mid-move.
    let r = std::thread::scope(|s| {
        let h = m
            .clock()
            .spawn_scoped(s, "op", || m.move_to([Some(20.0), Some(30.0), None], 60.0))
            .unwrap();
        m.clock().sleep(Duration::from_millis(300));
        sim.device(1).mute(true);
        h.join().unwrap()
    });
    trace.push(format!("faulted move {r:?} state {:?}", m.state()));
    sim.device(1).mute(false);
    trace.push(format!("recover {:?}", m.recover()));
    trace.push(format!("position {:?}", m.position()));
    m.with_devices(|devs, hub| {
        for d in devs.iter() {
            trace.push(format!(
                "clock rate {} offset {} residual {} samples {}",
                d.clock.rate,
                d.clock.offset,
                d.clock.max_residual(),
                d.clock.len()
            ));
        }
        for r in hub.relay_log() {
            trace.push(format!(
                "relay {:?} tick {} received {:?} queued {:?} written {:?}",
                r.group,
                r.trigger_tick,
                t(r.received),
                t(r.queued),
                r.written.iter().map(|w| w.map(t)).collect::<Vec<_>>()
            ));
        }
    });
    for x in sim.truths() {
        trace.push(format!(
            "endstop {:?} at {:?} {:?}",
            x.axis,
            t(x.at),
            x.toolhead
        ));
    }
    for i in 0..2 {
        let o = sim.device(i).outputs();
        trace.push(format!(
            "device {i}: {} step samples, steps {:?}, enabled {:?}",
            o.step_log.len(),
            o.steps,
            o.enabled
        ));
        trace.push(format!("device {i} step log {:?}", o.step_log));
    }
    trace.push(format!("end at {:?}", t(clock.now())));
    drop(m);
    sim.stop();
    trace
}

fn first_difference(a: &[String], b: &[String]) -> String {
    for (i, (x, y)) in a.iter().zip(b).enumerate() {
        if x != y {
            let n = 300;
            return format!(
                "entry {i}:\n  {}\n  {}",
                &x[..x.len().min(n)],
                &y[..y.len().min(n)]
            );
        }
    }
    format!("lengths {} vs {}", a.len(), b.len())
}

#[test]
fn same_inputs_same_trace_whatever_the_os_scheduler_does() {
    let a = scenario(42, None);
    let steps: usize = a
        .iter()
        .filter(|l| l.contains("step log"))
        .map(String::len)
        .sum();
    println!("trace: {} entries, step logs {} bytes", a.len(), steps);
    assert!(a.iter().any(|l| l.starts_with("relay ")), "no relayed stop");
    assert!(a.iter().any(|l| l.contains("Faulted")), "no fault");
    let b = scenario(42, None);
    assert!(a == b, "second run differs: {}", first_difference(&a, &b));
    let c = scenario(42, Some(0x5eed));
    // The trace is sensitive: other jitter draws give another trace.
    let d = scenario(43, None);
    assert!(a != d, "a different link seed gave the same trace");
    assert!(
        a == c,
        "perturbed run differs: {}",
        first_difference(&a, &c)
    );
}
