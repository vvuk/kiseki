// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The idle timeout (`machine { idle-timeout }`, docs/host-architecture.md
//! "Idle timeout"): once nothing has acted on the machine for the
//! configured time the motors are released and every heater and free fan
//! is turned off; a hold, an operation, a direct set or queued motion
//! keeps it from counting; no setting never fires. Virtual time.
//! (Jobs, paused jobs and G-code temperature waits: kiseki-gcode's
//! `idle_timeout` tests.)
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common;
use common::*;
use kiseki_config::Axis;
use kiseki_machine::sim::SimPrinter;
use kiseki_machine::*;
use std::time::Duration;

/// The service loop's period: the idle clock starts at the first pass
/// after the last activity, and the release runs at the deadline.
const PASS: Duration = Duration::from_millis(20);

fn text(timeout: Option<&str>) -> String {
    let t =
        std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
            .unwrap();
    match timeout {
        Some(v) => t + &format!("machine {{\n    idle-timeout {v}\n}}\n"),
        None => t,
    }
}

fn up(test: &str, timeout: Option<&str>) -> (Machine, SimPrinter) {
    let cfg = config_text(test, &text(timeout));
    bring_up(&cfg, &sim_opts([20.0, 20.0, 10.0]))
}

fn enabled(sim: &SimPrinter) -> Vec<bool> {
    sim.device(0)
        .outputs()
        .enabled
        .into_iter()
        .take(3)
        .collect()
}

fn target(m: &Machine, name: &str) -> f64 {
    m.temperatures()
        .into_iter()
        .find(|h| h.name == name)
        .unwrap()
        .target
}

fn duty(m: &Machine, name: &str) -> f64 {
    m.fans().into_iter().find(|f| f.name == name).unwrap().duty
}

fn end(m: Machine, sim: SimPrinter) {
    m.shutdown().unwrap();
    drop(m);
    sim.stop();
}

/// Everything a release switches off is on: motors (Ready), a heater
/// target, a free fan.
fn switch_on(m: &Machine) {
    m.set_temperature("hotend", 60.0).unwrap();
    m.set_fan("part", 0.5).unwrap();
}

fn assert_on(m: &Machine, sim: &SimPrinter) {
    assert_eq!(m.state(), State::Ready);
    assert!(enabled(sim).iter().all(|e| *e));
    assert_eq!(target(m, "hotend"), 60.0);
    assert_eq!(duty(m, "part"), 0.5);
}

fn assert_released(m: &Machine, sim: &SimPrinter) {
    let st = m.status();
    assert_eq!(st.state, State::Configured, "{st:?}");
    assert_eq!(st.homed, [false; 3]);
    assert_eq!(enabled(sim), [false; 3]);
    assert_eq!(target(m, "hotend"), 0.0);
    assert_eq!(duty(m, "part"), 0.0);
    assert!(st.idle_released_at.is_some());
    assert!(st.idle_release_in.is_none(), "fires once: {st:?}");
}

#[test]
fn fires_after_the_timeout_when_idle() {
    let (m, sim) = up("idle-fires", Some("5"));
    m.home(&[Axis::X]).unwrap();
    switch_on(&m);
    let t0 = m.clock().now();
    m.clock().sleep(2 * PASS);
    let st = m.status();
    assert_eq!(st.idle_timeout, Some(Duration::from_secs(5)));
    let left = st.idle_release_in.expect("counting");
    assert!(
        left <= Duration::from_secs(5) && left >= Duration::from_secs(5) - 3 * PASS,
        "{left:?}"
    );
    // Just before: everything still on.
    m.clock()
        .sleep(Duration::from_secs(5) - 2 * PASS - Duration::from_millis(5));
    assert_on(&m, &sim);
    // At the deadline (the clock started at the first pass after the set).
    m.clock().sleep(2 * PASS + Duration::from_millis(10));
    assert_released(&m, &sim);
    let at = m.status().idle_released_at.unwrap() - t0;
    assert!(
        at >= Duration::from_secs(5) && at <= Duration::from_secs(5) + 2 * PASS,
        "{at:?}"
    );
    // Once per idle stretch: it does not fire again, and the machine can
    // be used again at once.
    m.clock().sleep(Duration::from_secs(20));
    assert_eq!(m.status().idle_released_at.unwrap() - t0, at);
    m.enable().unwrap();
    assert_eq!(m.state(), State::Ready);
    end(m, sim);
}

#[test]
fn no_setting_never_fires() {
    let (m, sim) = up("idle-off", None);
    switch_on(&m);
    assert_eq!(m.status().idle_timeout, None);
    m.clock().sleep(Duration::from_secs(120));
    let st = m.status();
    assert!(st.idle_release_in.is_none() && st.idle_released_at.is_none());
    assert_on(&m, &sim);
    end(m, sim);
}

#[test]
fn off_never_fires() {
    let (m, sim) = up("idle-off-word", Some("\"off\""));
    switch_on(&m);
    m.clock().sleep(Duration::from_secs(120));
    assert_on(&m, &sim);
    end(m, sim);
}

#[test]
fn a_command_restarts_the_clock() {
    let (m, sim) = up("idle-reset", Some("5"));
    switch_on(&m);
    m.clock().sleep(Duration::from_secs(4));
    // A direct set is a command: the clock starts again.
    m.set_fan("part", 0.5).unwrap();
    m.clock().sleep(Duration::from_secs(4));
    assert_on(&m, &sim);
    // So is an operation (a move).
    m.home(&[Axis::X]).unwrap();
    m.clock().sleep(Duration::from_secs(4));
    assert_on(&m, &sim);
    m.clock().sleep(Duration::from_secs(1) + 2 * PASS);
    assert_released(&m, &sim);
    end(m, sim);
}

#[test]
fn status_reads_do_not_restart_the_clock() {
    let (m, sim) = up("idle-reads", Some("5"));
    switch_on(&m);
    let clk = m.clock().clone();
    let t0 = clk.now();
    for _ in 0..60 {
        let _ = m.status();
        let _ = m.temperatures();
        let _ = m.position();
        let _ = m.fans();
        clk.sleep(Duration::from_millis(100));
    }
    assert!(clk.elapsed(t0) >= Duration::from_secs(6));
    assert_released(&m, &sim);
    end(m, sim);
}

#[test]
fn never_during_a_move_and_counts_from_its_end() {
    let (m, sim) = up("idle-move", Some("2"));
    m.home(&[Axis::X]).unwrap();
    switch_on(&m);
    // About 9 s of motion, far beyond the timeout.
    let r = m.move_to([Some(200.0), None, None], 20.0).unwrap();
    let _ = r;
    let done = m.clock().now();
    assert_on(&m, &sim);
    // Queued motion (the command thread returned at once) counts too.
    m.queue_move([Some(20.0), None, None], None, 20.0).unwrap();
    m.clock().sleep(Duration::from_secs(5));
    assert_on(&m, &sim);
    m.wait_idle().unwrap();
    let rested = m.clock().now();
    assert!(
        rested - done > Duration::from_secs(8),
        "{:?}",
        rested - done
    );
    m.clock().sleep(Duration::from_secs(2) + 2 * PASS);
    assert_released(&m, &sim);
    let at = m.status().idle_released_at.unwrap();
    assert!(at >= rested + Duration::from_secs(2), "{:?}", at - rested);
    end(m, sim);
}

#[test]
fn never_while_a_hold_lives() {
    // A front end holds the machine busy for a command (a temperature
    // wait) or a whole job, paused included.
    let (m, sim) = up("idle-hold", Some("2"));
    switch_on(&m);
    let hold = m.hold_busy();
    m.clock().sleep(Duration::from_secs(30));
    assert_on(&m, &sim);
    assert!(m.status().idle_release_in.is_none());
    drop(hold);
    m.clock().sleep(Duration::from_secs(2) - PASS);
    assert_on(&m, &sim);
    m.clock().sleep(3 * PASS);
    assert_released(&m, &sim);
    end(m, sim);
}

#[test]
fn a_heater_at_its_target_is_idle() {
    let (m, sim) = up("idle-at-target", Some("10"));
    m.set_temperature("hotend", 60.0).unwrap();
    {
        // As M109 does: the wait is a command (held busy).
        let _hold = m.hold_busy();
        m.wait_temperature("hotend", TempWait::for_heater(false))
            .unwrap();
    }
    let reached = m.clock().now();
    m.clock().sleep(Duration::from_secs(5));
    assert_eq!(target(&m, "hotend"), 60.0, "held at its target");
    m.clock().sleep(Duration::from_secs(5) + 2 * PASS);
    assert_eq!(target(&m, "hotend"), 0.0);
    assert_eq!(m.state(), State::Configured);
    let at = m.status().idle_released_at.unwrap();
    assert!(at - reached <= Duration::from_secs(10) + 2 * PASS);
    end(m, sim);
}

#[test]
fn nothing_on_releases_nothing() {
    // Motors released, heaters and fans off: the timeout passes quietly.
    let (m, sim) = up("idle-nothing", Some("2"));
    m.disable().unwrap();
    m.clock().sleep(Duration::from_secs(5));
    let st = m.status();
    assert!(st.idle_released_at.is_none(), "{st:?}");
    assert!(st.idle_release_in.is_none(), "fired (nothing to do)");
    end(m, sim);
}

#[test]
fn the_countdown_runs_only_when_something_would_be_switched_off() {
    let (m, sim) = up("idle-countdown-nothing", Some("5"));
    m.disable().unwrap();
    m.clock().sleep(Duration::from_secs(1));
    assert!(
        m.status().idle_release_in.is_none(),
        "nothing on: no countdown"
    );
    // Something on again: the countdown starts from that set.
    m.set_fan("part", 0.5).unwrap();
    m.clock().sleep(Duration::from_secs(1));
    let left = m.status().idle_release_in.expect("counting");
    assert!(left <= Duration::from_secs(4) + 3 * PASS, "{left:?}");
    end(m, sim);
}

/// A temperature wait with no caller's hold (a library user): the machine
/// holds itself busy for it, so the release never fires mid-wait.
#[test]
fn a_temperature_wait_without_a_hold_is_busy() {
    let (m, sim) = up("idle-wait-nohold", Some("2"));
    m.set_temperature("hotend", 200.0).unwrap();
    let t0 = m.clock().now();
    m.wait_temperature("hotend", TempWait::for_heater(false))
        .expect("the wait ends at the target, not on a release");
    assert!(m.clock().now() - t0 > Duration::from_secs(4), "a long wait");
    let st = m.status();
    assert!(st.idle_released_at.is_none(), "{st:?}");
    assert_eq!(st.state, State::Ready);
    assert_eq!(target(&m, "hotend"), 200.0);
    end(m, sim);
}

/// The same for a range wait (`TEMPERATURE_WAIT`): the handle holds the
/// machine busy as long as it lives.
#[test]
fn a_range_wait_without_a_hold_is_busy() {
    let (m, sim) = up("idle-range-nohold", Some("2"));
    m.set_temperature("hotend", 200.0).unwrap();
    let t0 = m.clock().now();
    m.wait_temperature_range(
        TemperatureSource::Heater("hotend".into()),
        180.0,
        None,
        Duration::from_secs(300),
    )
    .expect("reaches the range");
    assert!(m.clock().now() - t0 > Duration::from_secs(4), "a long wait");
    let st = m.status();
    assert!(st.idle_released_at.is_none(), "{st:?}");
    assert_eq!(st.state, State::Ready);
    end(m, sim);
}

/// A heater calibration with no caller's hold: never released mid-way (it
/// would keep driving the heater on a "heaters off" machine); the clock
/// starts at its end.
#[test]
fn a_heater_calibration_without_a_hold_is_never_released() {
    let (m, sim) = up("idle-cal-nohold", Some("2"));
    let m = std::sync::Arc::new(m);
    let m2 = m.clone();
    let clk = m.clock().clone();
    let h = clk
        .spawn("idle-cal", move || {
            m2.calibrate_heater("hotend", 60.0, None)
        })
        .unwrap();
    let mut looks = 0;
    for _ in 0..400 {
        if h.is_finished() {
            break;
        }
        m.clock().sleep(Duration::from_millis(500));
        if h.is_finished() {
            break;
        }
        let st = m.status();
        assert!(
            st.idle_released_at.is_none(),
            "released mid-calibration: {st:?}"
        );
        assert!(st.idle_release_in.is_none(), "counting mid-calibration");
        assert_eq!(st.state, State::Ready);
        looks += 1;
    }
    h.join().unwrap().expect("calibration");
    assert!(
        looks > 10,
        "the calibration ran for a while ({looks} looks)"
    );
    let done = m.clock().now();
    m.clock().sleep(Duration::from_secs(2) + 3 * PASS);
    let st = m.status();
    let at = st.idle_released_at.expect("released after its end");
    assert!(at >= done, "after the calibration");
    assert_eq!(st.state, State::Configured);
    let m = std::sync::Arc::try_unwrap(m).ok().unwrap();
    end(m, sim);
}
