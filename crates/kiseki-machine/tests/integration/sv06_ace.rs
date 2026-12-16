// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The Sovol SV06 ACE example (`configs/printers/sovol-sv06-ace.kdl`, K-903)
//! on the simulator, in virtual time: X and Y home sensorless, Z homes on
//! the toolhead's probe trigger with both Z motors, and the toolhead ends
//! where the config says.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common;
use common::*;
use kiseki_config::{Axis, PrinterConfig};

fn sv06() -> PrinterConfig {
    kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(root().join("configs/printers/sovol-sv06-ace.kdl"), &opts()).unwrap(),
    )
}

#[test]
fn sv06_ace_homes_xy_sensorless_and_z_on_the_probe() {
    let cfg = sv06();
    let (m, sim) = bring_up(&cfg, &sim_opts([60.0, 80.0, 20.0]));
    m.home(&[Axis::X, Axis::Y]).unwrap();
    m.home(&[Axis::Z]).unwrap();
    let p = m.position().toolhead;
    let (x, y, z) = (p[0].unwrap(), p[1].unwrap(), p[2].unwrap());
    println!(
        "after homing: host {x} {y} {z}, physical {:?}",
        sim.toolhead()
    );
    // X homes at 0 and Y at -5; Z homing then takes the nozzle to the
    // `xy-position` (110, 110) and ends at the probe's 0 + the 2 mm retract.
    assert!((x - 110.0).abs() < 0.02, "X {x}");
    assert!((y - 110.0).abs() < 0.02, "Y {y}");
    assert!((z - 2.0).abs() < 0.02, "Z {z}");
    // Host and simulated toolhead agree.
    let t = sim.toolhead();
    for (i, h) in [x, y, z].iter().enumerate() {
        assert!((h - t[i]).abs() < 0.02, "axis {i}: host {h}, sim {}", t[i]);
    }
    drop(m);
    sim.stop();
}
