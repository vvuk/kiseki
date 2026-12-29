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
    // Z 100 after the hop.
    let (m, sim) = bring_up(&cfg, &sim_opts([150.0, 150.0, 95.0]));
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
    // Once in all: the halted device also holds the X endstop, so its lost
    // arming is not named a second time (K-355 review finding 2).
    assert_eq!(e.matches("main").count(), 1, "{e}");
    assert_eq!(e.matches("device(s)").count(), 1, "{e}");
    drop(m);
    sim.stop();
}

/// K-355: a device that holds only the sensor of the approach (the
/// Trident's Z probe on the toolhead board, relayed to the Z motors on the
/// main board) halted from outside once the motors have run to the end of
/// a missed approach, before the disarm (earlier, the motor device's
/// keepalive faults the group): the error names the halt, not "did not
/// trigger", and the machine faults.
#[test]
fn a_sensor_only_device_halted_at_the_end_of_the_approach_faults_and_says_so() {
    let cfg = config("trident-manta-ebb36.kdl");
    let idx = cfg.axis(Axis::Z).endstop.clone().unwrap();
    assert_ne!(
        idx.device, 0,
        "the Z sensor is on another device than the Z motors"
    );
    let (m, sim) = bring_up(&cfg, &sim_opts([150.0, 150.0, 100.0]));
    m.home(&[Axis::X, Axis::Y]).unwrap();
    sim.device(idx.device)
        .set_input(usize::from(idx.index), InputSource::Level(false));
    // The approach ends 256.5 mm below where Z stood before its hop (a
    // healthy miss at -156.5, after about 53 s).
    let r = std::thread::scope(|s| {
        let h = m
            .clock()
            .spawn_scoped(s, "home", || m.home(&[Axis::Z]))
            .unwrap();
        let mut polls = 0;
        while sim.toolhead()[2] > -156.5 + 1e-6 && polls < 120_000 {
            m.clock().sleep(Duration::from_millis(1));
            polls += 1;
        }
        // Into the settle after the planned end (50 ms), so the motor
        // device's 50 ms keepalive has not expired at the disarm.
        m.clock().sleep(Duration::from_millis(25));
        sim.device(idx.device).halt_device();
        h.join().unwrap()
    });
    let e = r.unwrap_err();
    let s = e.to_string();
    println!("{e}");
    assert!(matches!(e, MachineError::Faulted(_)), "{e:?}");
    assert!(!s.contains("did not trigger"), "{s}");
    assert!(
        s.contains("device(s) tool holding the trigger lost its arming"),
        "{s}"
    );
    assert!(matches!(m.state(), State::Faulted(_)), "{:?}", m.state());
    assert_eq!(m.homed(), [false; 3]);
    drop(m);
    sim.stop();
}

/// Home Z on the Trident with the toolhead's Z probe never triggering, and
/// do `act` to the toolhead device 25 ms into the settle after the
/// approach's planned end (the motor device's 50 ms keepalive has not yet
/// expired at the disarm).
fn home_z_and_at_the_end(
    act: impl FnOnce(&kiseki_machine::sim::SimPrinter, usize),
) -> (
    Result<Vec<HomingReport>, MachineError>,
    Machine,
    kiseki_machine::sim::SimPrinter,
) {
    let cfg = config("trident-manta-ebb36.kdl");
    let idx = cfg.axis(Axis::Z).endstop.clone().unwrap();
    assert_ne!(idx.device, 0);
    // Z 100 after the hop.
    let (m, sim) = bring_up(&cfg, &sim_opts([150.0, 150.0, 95.0]));
    m.home(&[Axis::X, Axis::Y]).unwrap();
    sim.device(idx.device)
        .set_input(usize::from(idx.index), InputSource::Level(false));
    let r = std::thread::scope(|s| {
        let h = m
            .clock()
            .spawn_scoped(s, "home", || m.home(&[Axis::Z]))
            .unwrap();
        let mut polls = 0;
        while sim.toolhead()[2] > -156.5 + 1e-6 && polls < 120_000 {
            m.clock().sleep(Duration::from_millis(1));
            polls += 1;
        }
        m.clock().sleep(Duration::from_millis(25));
        act(&sim, idx.device);
        h.join().unwrap()
    });
    (r, m, sim)
}

/// K-355 delta review finding 2: the toolhead's link slows to 30 ms each
/// way at the end of a missed approach (the relayed keepalive still
/// holds). Its group list misses the short timeout but answers before the
/// disarm ack: a slow link is not a silent device, so this stays the
/// healthy "did not trigger" with the machine Ready.
#[test]
fn a_sensor_link_that_slows_at_the_end_of_the_approach_is_a_healthy_miss() {
    let (r, m, sim) = home_z_and_at_the_end(|sim, dev| {
        let (down, up) = sim.delay(dev).unwrap();
        down.set(Duration::from_millis(30));
        up.set(Duration::from_millis(30));
    });
    let e = r.unwrap_err();
    println!("{e}");
    assert!(
        matches!(e, MachineError::Homing { axis: Axis::Z, .. }),
        "{e:?}"
    );
    assert!(e.to_string().contains("did not trigger"), "{e}");
    assert_eq!(m.state(), State::Ready);
    drop(m);
    sim.stop();
}

/// The toolhead goes fully silent at the end of a missed approach: the
/// machine faults (here through the motor device's keepalive, which trips
/// during the sensor's 500 ms disarm timeout; the host-level path that
/// reports the device `unanswered` is in kiseki-host
/// `a_silent_sensor_device_after_a_miss_...`), never "did not trigger"
/// with the machine Ready.
#[test]
fn a_sensor_only_device_silent_at_the_end_of_the_approach_faults() {
    let (r, m, sim) = home_z_and_at_the_end(|sim, dev| sim.device(dev).mute(true));
    let e = r.unwrap_err();
    let s = e.to_string();
    println!("{e}");
    assert!(matches!(e, MachineError::Faulted(_)), "{e:?}");
    assert!(!s.contains("did not trigger"), "{s}");
    assert!(matches!(m.state(), State::Faulted(_)), "{:?}", m.state());
    assert_eq!(m.homed(), [false; 3]);
    drop(m);
    sim.stop();
}
