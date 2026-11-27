// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Release every driver after the machine has sat Faulted for
//! `faulted-release-timeout`; `recover` before that cancels it.
// Real-time simulator: the test waits in real time.
#![allow(clippy::disallowed_methods)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

mod common;
use common::*;
use kiseki_config::Axis;
use kiseki_machine::sim::SimPrinter;
use kiseki_machine::*;
use std::time::Duration;

fn faulted(timeout: &str) -> (Machine, SimPrinter) {
    let text = std::fs::read_to_string(root().join("printers/ender3-skr-mini.kdl")).unwrap()
        + &format!("machine {{\n    faulted-release-timeout {timeout}\n}}\n");
    let cfg = config_text(&format!("faulted-release-{timeout}"), &text);
    let (m, sim) = bring_up(&cfg, &sim_opts([20.0, 20.0, 3.0]));
    m.home(&[Axis::X]).unwrap();
    std::thread::scope(|s| {
        let h = s.spawn(|| m.move_to([Some(200.0), None, None], 20.0));
        std::thread::sleep(Duration::from_millis(300));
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
fn drivers_are_released_after_the_timeout() {
    let _s = serial();
    let (m, sim) = faulted("1");
    let left = m.status().release_in.expect("release pending");
    assert!(
        left <= Duration::from_secs(1) && left > Duration::from_millis(300),
        "{left:?}"
    );
    assert!(enabled(&sim).iter().all(|e| *e));
    std::thread::sleep(Duration::from_millis(1_400));
    assert_eq!(enabled(&sim), [false; 3]);
    let st = m.status();
    assert!(st.fault_released && st.release_in.is_none(), "{st:?}");
    assert!(matches!(st.state, State::Faulted(_)));
    m.shutdown().unwrap();
    drop(m);
    sim.stop();
}

#[test]
fn recover_before_the_timeout_cancels_the_release() {
    let _s = serial();
    let (m, sim) = faulted("1");
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(m.recover().unwrap(), State::Ready);
    assert!(m.status().release_in.is_none());
    std::thread::sleep(Duration::from_millis(1_400));
    assert!(enabled(&sim).iter().all(|e| *e));
    assert!(!m.status().fault_released);
    m.shutdown().unwrap();
    drop(m);
    sim.stop();
}

#[test]
fn off_never_releases() {
    let _s = serial();
    let (m, sim) = faulted("\"off\"");
    assert!(m.status().release_in.is_none());
    m.shutdown().unwrap();
    drop(m);
    sim.stop();
}
