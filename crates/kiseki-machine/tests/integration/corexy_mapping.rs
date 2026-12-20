// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! CoreXY role mapping: `a = x + y`, `b = x - y` (mm of belt), with free
//! stepper names and an inverted motor, checked on raw simulated steps.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common;
use common::*;
use kiseki_config::{Drives, Role};

#[test]
fn corexy_belts_follow_the_sign_convention() {
    // Swap the motor ports and invert belt B: the mapping, not the port or
    // the name, decides what each motor does.
    let text = std::fs::read_to_string(root().join("configs/sim/corexy-4z-ebb36.kdl"))
        .unwrap()
        .replace(
            "stepper \"belt-a\" motor=\"main:X\"",
            "stepper \"belt-a\" motor=\"main:Y\"",
        )
        .replace(
            "stepper \"belt-b\" motor=\"main:Y\" {",
            "stepper \"belt-b\" motor=\"main:X\" {\n    invert-direction #true",
        );
    let cfg = config_text("corexy-mapping", &text);
    assert_eq!(
        (cfg.steppers[0].drives, cfg.steppers[1].drives),
        (Drives::Axis(Role::A), Drives::Axis(Role::B))
    );
    let k = kiseki_machine::kinematics::Kinematics::from_config(&cfg).unwrap();
    use kiseki_machine::kinematics::KinematicsModel as _;
    assert_eq!(k.jacobian(0, [0.0; 3]), [1.0, 1.0, 0.0]);
    assert_eq!(k.jacobian(1, [0.0; 3]), [1.0, -1.0, 0.0]);
    let spm = cfg.steppers[0].steps_per_mm();
    let (m, sim) = bring_up(&cfg, &sim_opts([280.0, 270.0, 6.0]));
    m.home(&[]).unwrap();
    let mut p = m.position().toolhead.map(Option::unwrap);
    for t in [
        [100.0, 100.0],
        [140.0, 100.0],
        [140.0, 130.0],
        [120.0, 160.0],
    ] {
        let s0 = sim.motor_steps();
        m.move_to([Some(t[0]), Some(t[1]), None], 50.0).unwrap();
        let s1 = sim.motor_steps();
        let (dx, dy) = (t[0] - p[0], t[1] - p[1]);
        // Config order: belt-a (on port Y, plain), belt-b (on port X, inverted).
        let da = (s1[0] - s0[0]) as f64 / spm;
        let db = -((s1[1] - s0[1]) as f64) / spm;
        println!("dx {dx:+} dy {dy:+}: A {da:+.4} mm, B {db:+.4} mm");
        assert!((da - (dx + dy)).abs() < 2.0 / spm, "A {da} vs {}", dx + dy);
        assert!((db - (dx - dy)).abs() < 2.0 / spm, "B {db} vs {}", dx - dy);
        let phys = sim.toolhead();
        assert!(
            (phys[0] - t[0]).abs() < 0.05 && (phys[1] - t[1]).abs() < 0.05,
            "{phys:?}"
        );
        p = m.position().toolhead.map(Option::unwrap);
    }
    drop(m);
    sim.stop();
}
