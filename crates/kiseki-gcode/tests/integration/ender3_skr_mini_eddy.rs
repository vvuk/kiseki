// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The real Ender 3 (`ender3-skr-mini-eddy.kdl`, which took over the
//! heaters of the former `ender3-heat-hwtest.kdl`) on the simulator, in
//! virtual time: it loads with both devices and both heaters, refuses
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
            root.join("configs/printers/ender3-skr-mini-eddy.kdl"),
            &LoadOptions {
                board_dirs: Vec::new(),
                ..Default::default()
            },
        )
        .unwrap(),
    )
}

#[test]
fn the_ender3_has_its_board_and_the_probe() {
    let c = config();
    assert_eq!(c.devices[0].board.id, "btt-skr-mini-e3-v3.0");
    assert!(c.eddy_probe.is_some());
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
    let xs = m.config().extruder().unwrap().steppers[0];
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

/// M106/M107 without `P` drive the toolhead's `part-fan` (`fan2` on this
/// Ender, which has no fan named `part`); with no `part-fan` they are
/// refused, naming the manual fans `P` can address.
#[test]
fn m106_drives_the_toolheads_part_fan() {
    let run = |cfg: PrinterConfig, seed: u64| {
        let (sim, links) = SimPrinter::spawn(
            &cfg,
            &SimOptions {
                clock: Some(kiseki_time::World::new(seed)),
                ..SimOptions::default()
            },
        )
        .unwrap();
        let m = Machine::start(cfg, links, MachineOptions::default()).unwrap();
        (m, sim)
    };
    let duty = |m: &Machine, n: &str| m.fans().into_iter().find(|f| f.name == n).unwrap().duty;
    let cfg = config();
    assert_eq!(cfg.part_fan(), Some("fan2"));
    let (m, sim) = run(cfg, 32);
    let mut it = Interpreter::default();
    it.run_line(&m, "M106 S255", 1).unwrap();
    m.wait_idle().unwrap();
    assert_eq!(duty(&m, "fan2"), 1.0);
    it.run_line(&m, "M107", 2).unwrap();
    m.wait_idle().unwrap();
    assert_eq!(duty(&m, "fan2"), 0.0);
    let _ = m.shutdown();
    drop(m);
    sim.stop();
    let mut cfg = config();
    cfg.toolheads[0].part_fan = None;
    let (m, sim) = run(cfg, 33);
    let e = it.run_line(&m, "M106 S255", 3).unwrap_err().to_string();
    assert!(
        e.contains("the toolhead names no `part-fan`") && e.contains("P<index> (fan2)"),
        "{e}"
    );
    let _ = m.shutdown();
    drop(m);
    sim.stop();
}
