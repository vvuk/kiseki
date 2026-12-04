// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Release every driver after the machine has sat Faulted for
//! `faulted-release-timeout`; `recover` before that cancels it. Virtual
//! time: the release runs exactly at the deadline.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

mod common;
use common::*;
use kiseki_config::Axis;
use kiseki_machine::sim::SimPrinter;
use kiseki_machine::*;
use std::time::Duration;

fn faulted(test: &str, timeout: &str) -> (Machine, SimPrinter) {
    let text =
        std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
            .unwrap()
            + &format!("machine {{\n    faulted-release-timeout {timeout}\n}}\n");
    let cfg = config_text(test, &text);
    let (m, sim) = bring_up(&cfg, &sim_opts([20.0, 20.0, 3.0]));
    m.home(&[Axis::X]).unwrap();
    std::thread::scope(|s| {
        let h = m
            .clock()
            .spawn_scoped(s, "op", || m.move_to([Some(200.0), None, None], 20.0))
            .unwrap();
        m.clock().sleep(Duration::from_millis(300));
        m.abort();
        assert!(h.join().unwrap().is_err());
    });
    assert!(matches!(m.state(), State::Faulted(_)));
    (m, sim)
}

fn enabled(sim: &SimPrinter) -> Vec<bool> {
    sim.device(0)
        .outputs()
        .enabled
        .into_iter()
        .take(3)
        .collect()
}

#[test]
fn drivers_are_released_exactly_at_the_timeout() {
    let (m, sim) = faulted("faulted-release-1", "1");
    let st = m.status();
    let since = st.faulted_since.expect("faulted");
    let deadline = since + Duration::from_secs(1);
    assert_eq!(st.release_in, Some(deadline - m.clock().now()));
    assert!(enabled(&sim).iter().all(|e| *e));
    // Just before the deadline: still energised.
    m.clock()
        .sleep(deadline - m.clock().now() - Duration::from_millis(1));
    assert!(enabled(&sim).iter().all(|e| *e));
    assert!(!m.status().fault_released);
    m.clock().sleep(Duration::from_millis(50));
    let st = m.status();
    assert_eq!(st.release_started_at, Some(deadline), "release instant");
    let confirmed = st.fault_released_at.expect("confirmed") - deadline;
    // The replies (one 300 us round trip) are picked up by the next
    // service pass, 20 ms later.
    assert_eq!(confirmed, Duration::from_millis(20));
    assert!(
        st.fault_released && st.release_in.is_none() && st.unreleased.is_empty(),
        "{st:?}"
    );
    assert_eq!(enabled(&sim), [false; 3]);
    assert!(matches!(st.state, State::Faulted(_)));
    m.shutdown().unwrap();
    drop(m);
    sim.stop();
}

#[test]
fn recover_before_the_timeout_cancels_the_release() {
    let (m, sim) = faulted("faulted-release-recover", "1");
    m.clock().sleep(Duration::from_millis(300));
    assert_eq!(m.recover().unwrap(), State::Ready);
    assert!(m.status().release_in.is_none());
    m.clock().sleep(Duration::from_millis(1_400));
    assert!(enabled(&sim).iter().all(|e| *e));
    assert!(!m.status().fault_released);
    m.shutdown().unwrap();
    drop(m);
    sim.stop();
}

#[test]
fn off_never_releases() {
    let (m, sim) = faulted("faulted-release-off", "\"off\"");
    assert!(m.status().release_in.is_none());
    m.clock().sleep(Duration::from_secs(700));
    assert!(enabled(&sim).iter().all(|e| *e));
    m.shutdown().unwrap();
    drop(m);
    sim.stop();
}

#[test]
fn a_silent_device_does_not_delay_the_others_and_is_retried() {
    // Belt B on the toolhead board; the toolhead never releases on host
    // loss by itself, so only the host can release it.
    let text = std::fs::read_to_string(root().join("configs/sim/corexy-4z-ebb36.kdl"))
        .unwrap()
        .replace(
            "stepper \"belt-b\" motor=\"main:Y\"",
            "stepper \"belt-b\" motor=\"tool:E\"",
        )
        // The extruder moves to the port belt B left.
        .replace(
            "stepper \"extruder\" motor=\"tool:E\"",
            "stepper \"extruder\" motor=\"main:Y\"",
        )
        .replace(
            "node-id=1\n}",
            "node-id=1\n    host-loss-timeout \"off\"\n}",
        )
        + "machine {\n    faulted-release-timeout 2\n}\n";
    let cfg = config_text("faulted-release-silent", &text);
    let (m, sim) = bring_up(&cfg, &sim_opts([150.0, 150.0, 6.0]));
    m.home(&[Axis::X, Axis::Y]).unwrap();
    std::thread::scope(|s| {
        let h = m
            .clock()
            .spawn_scoped(s, "op", || m.move_to([Some(20.0), Some(40.0), None], 30.0))
            .unwrap();
        m.clock().sleep(Duration::from_millis(300));
        m.abort();
        assert!(h.join().unwrap().is_err());
    });
    let since = m.status().faulted_since.unwrap();
    let deadline = since + Duration::from_secs(2);
    sim.device(1).mute(true);
    m.clock()
        .sleep(deadline - m.clock().now() + Duration::from_millis(500));
    let t0 = m.clock().now();
    let st = m.status();
    assert_eq!(
        m.clock().now(),
        t0,
        "status must not wait for the silent device"
    );
    assert_eq!(st.release_started_at, Some(deadline));
    assert_eq!(st.unreleased, ["tool"], "{st:?}");
    assert!(!st.fault_released);
    // The mainboard released at once; the toolhead motor is still on.
    let main_on: Vec<bool> = sim
        .device(0)
        .outputs()
        .enabled
        .into_iter()
        .take(6)
        .collect();
    assert_eq!(main_on, [false; 6]);
    assert!(sim.device(1).outputs().enabled[0]);
    // Back on the link: the next retry (every 1 s) releases it.
    sim.device(1).mute(false);
    m.clock().sleep(Duration::from_millis(1_600));
    let st = m.status();
    assert!(st.fault_released && st.unreleased.is_empty(), "{st:?}");
    assert!(!sim.device(1).outputs().enabled[0]);
    m.shutdown().unwrap();
    drop(m);
    sim.stop();
}
