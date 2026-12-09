// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A device halted from outside in the middle of a homing approach: the
//! error says so and the machine takes the existing fault policy
//! (Faulted), instead of "did not trigger" and Ready. A real missed
//! trigger on a healthy device is unchanged.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common;
use common::*;
use kiseki_config::Axis;
use kiseki_machine::*;
use kiseki_sim::InputSource;
use std::time::Duration;

/// Run `home` of `axis` on a thread and halt device `dev` from outside
/// after `after` of virtual time, mid-approach.
fn home_and_halt(
    m: &Machine,
    sim: &kiseki_machine::sim::SimPrinter,
    axis: Axis,
    dev: usize,
    after: Duration,
) -> Result<Vec<HomingReport>, MachineError> {
    std::thread::scope(|s| {
        let h = m
            .clock()
            .spawn_scoped(s, "home", || m.home(&[axis]))
            .unwrap();
        m.clock().sleep(after);
        sim.device(dev).halt_device();
        h.join().unwrap()
    })
}

fn assert_halted_report(r: Result<Vec<HomingReport>, MachineError>, m: &Machine) {
    let e = r.unwrap_err();
    let s = e.to_string();
    println!("{e}");
    assert!(matches!(e, MachineError::Faulted(_)), "{e:?}");
    assert!(
        !s.contains("did not trigger") && !s.contains("no stall"),
        "{s}"
    );
    assert!(s.contains("halted"), "{s}");
    assert!(matches!(m.state(), State::Faulted(_)), "{:?}", m.state());
    assert_eq!(m.homed(), [false; 3]);
}

#[test]
fn switch_homing_halted_from_outside_faults_and_says_so() {
    let mut cfg = config("ender3-skr-mini-test-fixture.kdl");
    cfg.axes[0].max = 20.0;
    let (m, sim) = bring_up(&cfg, &sim_opts([10.0, 10.0, 3.0]));
    // Never triggers: the approach is still running at 100 ms.
    sim.device(0).set_input(0, InputSource::Level(false));
    let r = home_and_halt(&m, &sim, Axis::X, 0, Duration::from_millis(100));
    assert_halted_report(r, &m);
    drop(m);
    sim.stop();
}

#[test]
fn sensorless_homing_halted_from_outside_faults_and_says_so() {
    let cfg = config("trident-manta-ebb36.kdl");
    let (m, sim) = bring_up(&cfg, &sim_opts([150.0, 150.0, 100.0]));
    sim.device(0).tmc().lock().unwrap().chips[0].stall_fault = kiseki_sim::StallFault::NeverStalls;
    let r = home_and_halt(&m, &sim, Axis::X, 0, Duration::from_millis(1000));
    assert_halted_report(r, &m);
    // The fault path restored SpreadCycle; the homing released nothing
    // (ksk-k5sd).
    let g: Vec<u32> = {
        let t = sim.device(0).tmc();
        let t = t.lock().unwrap();
        t.chips[0]
            .writes
            .iter()
            .filter(|w| w.0 == 0)
            .map(|w| w.1)
            .collect()
    };
    assert!(g.last().unwrap() & (1 << 2) != 0, "restored: {g:x?}");
    assert_eq!(sim.device(0).outputs().releases[0], 0, "never released");
    drop(m);
    sim.stop();
}

/// Travel exhausted on a healthy device: exactly the old message and
/// behaviour (not a fault).
#[test]
fn a_missed_trigger_on_a_healthy_device_is_still_did_not_trigger() {
    let mut cfg = config("ender3-skr-mini-test-fixture.kdl");
    cfg.axes[0].max = 20.0;
    let (m, sim) = bring_up(&cfg, &sim_opts([10.0, 10.0, 3.0]));
    sim.device(0).set_input(0, InputSource::Level(false));
    let e = m.home(&[Axis::X]).unwrap_err();
    assert!(
        matches!(e, MachineError::Homing { axis: Axis::X, .. }),
        "{e:?}"
    );
    assert!(
        e.to_string().contains("did not trigger within 30.0 mm"),
        "{e}"
    );
    assert_eq!(m.state(), State::Ready);
    drop(m);
    sim.stop();
}

/// Finding 1: several motors on one device (CoreXY: both belts) name the
/// device once, not once per motor.
#[test]
fn the_message_names_each_device_once() {
    let cfg = config("corexy-4z-ebb36.kdl");
    let idx = cfg.axis(Axis::X).endstop.clone().unwrap();
    let (m, sim) = bring_up(&cfg, &sim_opts([150.0, 150.0, 50.0]));
    sim.device(idx.device)
        .set_input(usize::from(idx.index), InputSource::Level(true));
    let r = home_and_halt(&m, &sim, Axis::X, 0, Duration::from_millis(500));
    let e = r.unwrap_err().to_string();
    println!("{e}");
    assert!(e.contains("device(s) main stopped the motors"), "{e}");
    assert!(!e.contains("main, main"), "{e}");
    drop(m);
    sim.stop();
}
