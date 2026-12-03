// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The heater first-run config for the Ender 3 (`ender3-heat-hwtest.kdl`,
//! a layer over `ender3-hwtest.kdl`) on the simulator, in virtual time:
//! it loads, keeps the wired machine of the layer under it, refuses
//! extrusion while the hotend is cold, heats to a low target and extrudes
//! a little once hot, and refuses targets above its first-run limits.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_gcode::Interpreter;
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::{Machine, MachineOptions};
use std::path::Path;

fn config() -> PrinterConfig {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            root.join("configs/printers/ender3-heat-hwtest.kdl"),
            &LoadOptions {
                board_dirs: Vec::new(),
                ..Default::default()
            },
        )
        .unwrap(),
    )
}

#[test]
fn heat_config_keeps_the_wired_machine_and_adds_the_heaters() {
    let c = config();
    let base = PrinterConfig::load(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../configs/printers/ender3-hwtest.kdl"),
        &LoadOptions::default(),
    )
    .unwrap();
    assert_eq!(c.steppers.len(), base.steppers.len());
    assert_eq!(c.devices[0].board.id, base.devices[0].board.id);
    assert!(c.eddy_probe.is_none());
    let names: Vec<_> = c.heaters.iter().map(|h| h.name.as_str()).collect();
    assert_eq!(names, ["hotend", "bed"]);
    assert!(
        c.heaters
            .iter()
            .all(|h| h.sensor_type == "epcos-b57560g104f")
    );
    assert_eq!(c.heaters[0].max_target, 220.0);
    assert_eq!(c.heaters[1].max_target, 70.0);
    assert_eq!(c.heaters[0].min_extrude_temp, Some(170.0));
    assert!(c.sensors.is_empty());
    assert_eq!(c.fans.len(), 2);
}

#[test]
fn heats_guards_cold_extrusion_and_extrudes_when_hot() {
    let cfg = config();
    let (sim, links) = SimPrinter::spawn(
        &cfg,
        &SimOptions {
            clock: Some(kiseki_time::World::new(31)),
            start: Some([100.0, 100.0, 10.0]),
            ..SimOptions::default()
        },
    )
    .unwrap();
    let m = Machine::start(cfg, links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    let mut it = Interpreter::default();
    // Cold: the guard refuses the extrusion.
    it.run_line(&m, "M83", 1).unwrap();
    let cold = it
        .run_line(&m, "G1 E2 F60", 2)
        .map_err(|e| e.to_string())
        .and_then(|_| m.wait_idle().map_err(|e| e.to_string()));
    let why = cold.unwrap_err();
    assert!(
        why.contains("cold extrusion") || why.contains("min-extrude"),
        "{why}"
    );
    m.recover().unwrap();
    m.enable().unwrap();
    // Above the first-run limit: refused.
    assert!(it.run_line(&m, "M104 S250", 3).is_err());
    assert!(it.run_line(&m, "M140 S100", 4).is_err());
    // Low target, M105, hot: a small extrusion runs.
    it.run_line(&m, "M83", 5).unwrap();
    it.run_line(&m, "M109 S180", 6).unwrap();
    it.run_line(&m, "M105", 7).unwrap();
    it.run_line(&m, "G1 E2 F60", 8).unwrap();
    m.wait_idle().unwrap();
    let hot = m.temperatures();
    assert!(hot.iter().any(|h| h.target == 180.0));
    let xs = m.config().extruder.as_ref().unwrap().stepper;
    // The motor's raw count: this config inverts the extruder (measured
    // on the printer, 2026-12-02), so a feed counts down.
    let st = &m.config().steppers[xs];
    let sign = if st.invert { -1.0 } else { 1.0 };
    let e = sign * sim.motor_steps()[xs] as f64 / st.steps_per_mm();
    assert!((e - 2.0).abs() < 0.01, "extruded {e} mm");
    let _ = m.shutdown();
    drop(m);
    sim.stop();
}
