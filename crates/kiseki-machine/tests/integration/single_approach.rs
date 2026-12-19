// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Homing with the slow second approach turned off (`second-approach #false`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common;
use common::*;
use kiseki_config::Axis;

#[test]
fn single_approach_homes_on_the_fast_trigger() {
    let text =
        std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
            .unwrap()
            .replacen("second-speed 5\n", "second-approach #false\n", 1);
    let cfg = config_text("single-approach", &text);
    assert_eq!(
        cfg.axis(Axis::X).homing.as_ref().unwrap().second_speed,
        None
    );
    let (m, sim) = bring_up(&cfg, &sim_opts([120.0, 20.0, 3.0]));
    let r = m.home(&[Axis::X, Axis::Y]).unwrap();
    assert_eq!(r[0].approaches.len(), 1, "X: single approach");
    assert_eq!(r[1].approaches.len(), 2, "Y: two approaches");
    // Reference from the fast trigger: host and physical X agree to the
    // reference uncertainty (local sensor: exact up to a microstep).
    let x = m.position().toolhead[0].unwrap();
    let err = x - sim.toolhead()[0];
    println!(
        "X after single-approach homing {x}, error {err:+.4} mm, report {:?}",
        r[0]
    );
    assert!(err.abs() < 0.02, "error {err}");
    // Final retract: homing position 0 + retract 5.
    assert!((x - 5.0).abs() < 0.02, "{x}");
    drop(m);
    sim.stop();
}

#[test]
fn a_slow_switch_approach_longer_than_half_the_tick_wrap_homes() {
    // X at 1 mm/s from X 225: the approach runs 225 s, past half the
    // simulator's 10 MHz tick wrap (214 s). The position at the trigger is
    // read from the stream start's tick, which must not be extended a wrap
    // late.
    let text =
        std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
            .unwrap()
            .replacen(
                "speed 50\n        second-speed 5\n",
                "speed 1\n        second-approach #false\n",
                1,
            );
    let cfg = config_text("slow-switch-wrap", &text);
    assert_eq!(cfg.axis(Axis::X).homing.as_ref().unwrap().speed, 1.0);
    let (m, sim) = bring_up(&cfg, &sim_opts([225.0, 20.0, 3.0]));
    let t0 = sim.clock().now();
    let r = m.home(&[Axis::X]).unwrap();
    let took = sim.clock().now().duration_since(t0);
    assert!(took.as_secs() > 215, "the approach ran {took:?}");
    let x = m.position().toolhead[0].unwrap();
    let err = x - sim.toolhead()[0];
    println!(
        "X after {took:?}: {x}, error {err:+.4} mm, report {:?}",
        r[0]
    );
    assert!(err.abs() < 0.02, "error {err}");
    drop(m);
    sim.stop();
}
