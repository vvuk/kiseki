// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Second review fixes: abort interrupts homing and is a no-op when idle,
//! faults latched before the machine saw them (earlier session, or missed),
//! liveness while Faulted, homing plan validated before any motion, endstop
//! input range.
// Real-time test (see docs/development.md, "Time in tests").
#![allow(clippy::disallowed_methods)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

mod common;
use common::*;
use kiseki_config::Axis;
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::*;
use kiseki_proto::{FaultCode, HostTimeout};
use std::time::{Duration, Instant};

fn ender(start: [f64; 3]) -> (Machine, SimPrinter, kiseki_config::PrinterConfig) {
    let cfg = config("ender3-skr-mini.kdl");
    let (m, sim) = bring_up(&cfg, &sim_opts(start));
    (m, sim, cfg)
}

#[test]
fn abort_interrupts_a_homing_approach() {
    let _s = serial();
    // X far from its endstop: the fast approach runs for seconds.
    let (m, sim, _) = ender([200.0, 20.0, 3.0]);
    let (r, lag) = std::thread::scope(|s| {
        let h = s.spawn(|| m.home(&[Axis::X]));
        std::thread::sleep(Duration::from_millis(700));
        let at = Instant::now();
        m.abort();
        let r = h.join().unwrap();
        (r, at.elapsed())
    });
    println!("abort returned after {lag:?}: {r:?}");
    assert!(
        matches!(r, Err(MachineError::Faulted(ref s)) if s.contains("abort")),
        "{r:?}"
    );
    assert!(lag < Duration::from_millis(500), "{lag:?}");
    let a = sim.motor_steps();
    std::thread::sleep(Duration::from_millis(150));
    assert_eq!(a, sim.motor_steps(), "still moving after abort");
    // Stopped well before the endstop: the axis is not homed.
    assert!(sim.toolhead()[0] > 50.0, "{}", sim.toolhead()[0]);
    assert_eq!(m.homed(), [false; 3]);
    assert!(matches!(m.state(), State::Faulted(_)));
    // Recover, then homing works again (the abort does not linger).
    assert_eq!(m.recover().unwrap(), State::Ready);
    m.home(&[Axis::X]).unwrap();
    assert!(m.homed()[0]);
    m.shutdown().unwrap();
    drop(m);
    sim.stop();
}

#[test]
fn abort_while_idle_does_not_poison_the_next_operation() {
    let _s = serial();
    let (m, sim, _) = ender([20.0, 20.0, 3.0]);
    m.abort();
    assert_eq!(m.state(), State::Ready);
    m.home(&[Axis::X, Axis::Y]).unwrap();
    m.abort();
    m.move_to([Some(40.0), None, None], 50.0).unwrap();
    assert_eq!(m.state(), State::Ready);
    m.shutdown().unwrap();
    drop(m);
    sim.stop();
}

/// Let `device` 0 latch `HostLost` without the machine seeing it: hold the
/// machine lock (the service thread is locked out) past a 1 s host-loss
/// timeout with its motors enabled, and drain the fault event.
fn latch_host_lost_unseen(m: &Machine) {
    m.with_devices(|devs, _| {
        let c = &mut devs[0].client;
        c.host_timeout(Some(HostTimeout::Millis(1_000))).unwrap();
        std::thread::sleep(Duration::from_millis(1_600));
        c.pump(Duration::from_millis(20)).unwrap();
        c.drain_events();
    });
}

#[test]
fn recover_clears_a_fault_the_machine_did_not_see() {
    let _s = serial();
    let cfg = config("ender3-skr-mini.kdl");
    let mut so = sim_opts([20.0, 20.0, 3.0]);
    so.time_scale = 1.0;
    let (m, sim) = bring_up(&cfg, &so);
    latch_host_lost_unseen(&m);
    // The device released its drivers; the machine still says Ready.
    assert!(sim.device(0).outputs().enabled.iter().all(|e| !e));
    // recover() asks the devices: the fault is found, cleared, recovered.
    let st = m.recover().unwrap();
    assert_eq!(st, State::Configured);
    m.enable().unwrap();
    assert_eq!(m.state(), State::Ready);
    m.with_devices(|devs, _| {
        assert!(devs[0].client.clear_fault().unwrap().is_none());
    });
    // Nothing latched: recover() is a no-op that keeps homing.
    m.home(&[Axis::X]).unwrap();
    assert_eq!(m.recover().unwrap(), State::Ready);
    assert!(m.homed()[0]);
    m.shutdown().unwrap();
    drop(m);
    sim.stop();
}

#[test]
fn fault_from_an_earlier_session_is_reported_and_cleared_at_connect() {
    let _s = serial();
    let cfg = config("ender3-skr-mini.kdl");
    let so = SimOptions {
        pty: true,
        time_scale: 1.0,
        start: Some([20.0, 20.0, 3.0]),
        ..SimOptions::default()
    };
    let (sim, links) = SimPrinter::spawn(&cfg, &so).unwrap();
    let path = sim.pty_path(0).unwrap().to_string();
    // Session 1 ends with HostLost latched on the device.
    let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    latch_host_lost_unseen(&m);
    assert!(m.cleared_faults().is_empty());
    drop(m);
    // Session 2: reported, cleared, bring-up and enable work.
    let link = kiseki_link::serial::SerialLink::open(&path).unwrap();
    let m = Machine::start(
        cfg,
        vec![MachineLink::Serial(link)],
        MachineOptions::default(),
    )
    .unwrap();
    let c = m.cleared_faults();
    assert_eq!(c.len(), 1, "{c:?}");
    assert_eq!(c[0].fault.code, FaultCode::HostLost);
    let msg = c[0].to_string();
    println!("{msg}");
    assert!(msg.contains("HostLost") && msg.contains("previous session"));
    m.enable().unwrap();
    assert_eq!(m.state(), State::Ready);
    m.shutdown().unwrap();
    drop(m);
    sim.stop();
}

#[test]
fn faulted_host_keeps_devices_alive() {
    let _s = serial();
    let cfg = config("ender3-skr-mini.kdl");
    let mut so = sim_opts([20.0, 20.0, 3.0]);
    so.time_scale = 1.0;
    let (m, sim) = bring_up(&cfg, &so);
    m.with_devices(|devs, _| {
        devs[0]
            .client
            .host_timeout(Some(HostTimeout::Millis(1_000)))
            .unwrap();
    });
    // Fault the machine (abort a move): drivers stay enabled.
    m.home(&[Axis::X]).unwrap();
    std::thread::scope(|s| {
        let h = s.spawn(|| m.move_to([Some(200.0), None, None], 20.0));
        std::thread::sleep(Duration::from_millis(300));
        m.abort();
        assert!(h.join().unwrap().is_err());
    });
    assert!(matches!(m.state(), State::Faulted(_)));
    let on = sim.device(0).outputs().enabled;
    assert!(on.iter().take(3).all(|e| *e), "{on:?}");
    // Faulted but alive for 3x the host-loss timeout: nothing is released.
    std::thread::sleep(Duration::from_millis(3_000));
    assert_eq!(sim.device(0).outputs().enabled, on);
    m.with_devices(|devs, _| {
        let f = devs[0].client.clear_fault().unwrap();
        assert!(f.is_none_or(|f| f.code != FaultCode::HostLost), "{f:?}");
    });
    assert_eq!(m.recover().unwrap(), State::Ready);
    m.shutdown().unwrap();
    drop(m);
    sim.stop();
}

#[test]
fn homing_plan_is_validated_before_any_motion() {
    let _s = serial();
    let mut cfg = config("ender3-skr-mini.kdl");
    // Only the slow approach is too slow to queue whole.
    cfg.axes[0].homing.as_mut().unwrap().second_speed = 0.1;
    let (sim, links) = SimPrinter::spawn(&cfg, &sim_opts([20.0, 20.0, 3.0])).unwrap();
    let opts = MachineOptions {
        max_segment_ticks: 4_000,
        ..MachineOptions::default()
    };
    let m = Machine::start(cfg, links, opts).unwrap();
    m.enable().unwrap();
    let before = sim.motor_steps();
    match m.home(&[Axis::X]) {
        Err(e @ MachineError::Refused(_)) => {
            println!("{e}");
            assert!(e.to_string().contains("slow approach"));
        }
        r => panic!("{r:?}"),
    }
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(sim.motor_steps(), before, "moved before refusing");
    assert_eq!(m.state(), State::Ready);
    drop(m);
    sim.stop();
}

#[test]
fn endstop_input_beyond_the_levels_bitmask_is_refused_at_connect() {
    let _s = serial();
    let cfg = config("ender3-skr-mini.kdl");
    let (sim, links) = SimPrinter::spawn(&cfg, &sim_opts([20.0, 20.0, 3.0])).unwrap();
    let mut bad = cfg.clone();
    let s = bad
        .steppers
        .iter_mut()
        .find(|s| s.endstop.is_some())
        .unwrap();
    s.endstop.as_mut().unwrap().index = 32;
    match Machine::connect(bad, links, MachineOptions::default()) {
        Err(e @ MachineError::MissingResource { .. }) => {
            println!("{e}");
            assert!(e.to_string().contains("0..31"));
        }
        r => panic!("{:?}", r.map(|_| ())),
    }
    sim.stop();
}
