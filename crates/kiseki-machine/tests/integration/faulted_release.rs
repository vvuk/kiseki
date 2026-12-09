// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Release every driver after the machine has sat Faulted for
//! `faulted-release-timeout`; `recover` before that cancels it. Virtual
//! time: the release runs exactly at the deadline.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common;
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

/// ksk-c539: Faulted for longer than half a device-tick wrap (215 s at the
/// simulator's 10 MHz) with no clock sample, then recover. The re-sync
/// must start the model afresh (not mix its new samples with the stale
/// ones, which were extended 2^32 ticks wrong or, at equal RTT, kept
/// in place of the new ones), recover must reach Ready with the drivers
/// still enabled (its alignment move runs) and a move must work.
#[test]
fn recover_after_a_long_faulted_wait_resyncs_from_scratch() {
    let (m, sim) = faulted("faulted-release-long-wait", "\"off\"");
    let before = m.status().devices[0].samples;
    assert!(before > 16, "{before} samples before the fault");
    m.clock().sleep(Duration::from_secs(300));
    // The link got faster meanwhile: the new samples have a lower RTT than
    // the old ones, so without the restart they would be fitted with the
    // stale ones (a garbage slope).
    let (down, up) = sim.delay(0).unwrap();
    down.set(Duration::from_micros(50));
    up.set(Duration::from_micros(50));
    assert_eq!(m.recover().unwrap(), State::Ready);
    assert!(enabled(&sim).iter().all(|e| *e));
    let d = &m.status().devices[0];
    assert!(
        d.samples < 16 && d.samples >= 8,
        "stale samples kept: {} in the model ({before} before)",
        d.samples
    );
    // The simulated device 0 drifts by 75 ppm; a fit over the new samples
    // alone (not a garbage slope) finds it, and says it is sure within
    // the triggered-move limit a moment ahead (350 ms fit, ksk-c539).
    assert!((d.ppm - 75.0).abs() < 15.0, "ppm {}", d.ppm);
    assert!(
        d.uncertainty < Duration::from_micros(350),
        "uncertainty {:?}",
        d.uncertainty
    );
    m.home(&[Axis::X]).unwrap();
    m.move_to([Some(30.0), None, None], 20.0).unwrap();
    m.shutdown().unwrap();
    drop(m);
    sim.stop();
}
