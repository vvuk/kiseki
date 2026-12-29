// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `HOME_AXIS` through G-code on the simulated Sovol Zero, in virtual time.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_gcode::Interpreter;
use kiseki_machine::Machine;
use kiseki_machine::sim::{SimOptions, SimPrinter, with_model_calibration};
use kiseki_sim::{SimEddyProbeSpec, SimNozzleContact};

#[test]
fn home_axis_homes_as_g28_and_z_by_tap() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let cfg = with_model_calibration(
        PrinterConfig::load(
            root.join("configs/printers/sovol-zero.kdl"),
            &LoadOptions::default(),
        )
        .unwrap(),
    );
    let so = SimOptions {
        clock: Some(kiseki_time::World::new(5)),
        eddy_probe_spec: Some(SimEddyProbeSpec {
            contact: Some(SimNozzleContact::default()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let (sim, links) = SimPrinter::spawn(&cfg, &so).unwrap();
    let m = Machine::start(cfg, links, Default::default()).unwrap();
    m.enable().unwrap();
    let mut it = Interpreter::default();
    let e = it.run_line(&m, "HOME_AXIS Z METHOD=tap", 1).unwrap_err();
    assert!(e.to_string().contains("home X and Y first"), "{e}");
    it.run_line(&m, "HOME_AXIS X", 1).unwrap();
    assert_eq!(m.homed(), [true, false, false]);
    it.run_line(&m, "HOME_AXIS Y", 1).unwrap();
    // Scan only: the nozzle stays off the bed.
    sim.reset_min_nozzle_gap();
    it.run_line(&m, "HOME_AXIS Z", 1).unwrap();
    it.run_line(&m, "HOME_AXIS Z METHOD=scan", 1).unwrap();
    it.run_line(&m, "G28 Z", 1).unwrap();
    assert!(sim.min_nozzle_gap() > 1.0, "{}", sim.min_nozzle_gap());
    let r = it.run_line(&m, "HOME_AXIS Z METHOD=tap", 1).unwrap();
    let r = format!("{r:?}");
    assert!(r.contains("Z homed by tap at X75.00 Y75.00"), "{r}");
    assert!(sim.min_nozzle_gap() < -0.03, "{}", sim.min_nozzle_gap());
    assert_eq!(m.homed(), [true; 3]);
}

/// A macro of that name overrides the command only with `rename-previous`.
#[test]
fn a_macro_named_home_axis_needs_rename_previous() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = std::env::temp_dir().join(format!("kiseki-home-axis-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let load = |node: &str| {
        let file = dir.join("top.kdl");
        let text = format!("format-version 1\ninclude \"sovol-zero.kdl\"\n{node}\n");
        std::fs::write(&file, text).unwrap();
        PrinterConfig::load(
            &file,
            &LoadOptions {
                board_dirs: vec![root.join("configs/boards")],
                include_dirs: vec![root.join("configs/printers")],
                ..Default::default()
            },
        )
    };
    let e = load(r#"gcode-macro "HOME_AXIS" { gcode "G28 Z"; }"#).unwrap_err();
    assert!(e.to_string().contains("rename-previous"), "{e}");
    load(r#"gcode-macro "HOME_AXIS" rename-previous="HOME_AXIS_BASE" { gcode "HOME_AXIS_BASE {args}"; }"#)
        .unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}
