// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Bed mesh through G-code on the simulator, in virtual time: the full
//! sequences (Trident: G28, Z_TILT_ADJUST, BED_MESH_CALIBRATE, a short
//! heated print; Ender 3: G28, G29, the same print) and the commands'
//! parsing.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_gcode::{Command, parse_line};
use kiseki_machine::sim::{BedSurface, SimOptions};
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn load(name: &str) -> PrinterConfig {
    kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            root()
                .join(if name.starts_with("corexy") || name.starts_with("sovol") {
                    "configs/sim"
                } else {
                    "configs/printers"
                })
                .join(name),
            &LoadOptions {
                board_dirs: Vec::new(),
                ..Default::default()
            },
        )
        .unwrap(),
    )
}

fn bed(c: f64, r: f64) -> BedSurface {
    BedSurface {
        centre: (c, c),
        radius: r,
        bowl: 0.2,
        twist: 0.1,
        bumps: 0.03,
        bump_count: 5,
        bump_width: r / 4.0,
        bump_seed: 3,
    }
}

fn print_with(
    cfg: &PrinterConfig,
    start: [f64; 3],
    s: BedSurface,
    after_home: &str,
) -> kiseki_gcode::sim::SimRun {
    let prog = std::fs::read_to_string(root().join("configs/printers/small-print.gcode"))
        .unwrap()
        .replace("\nG28\n", &format!("\nG28\n{after_home}\nM114\n"));
    let so = SimOptions {
        seed: 5,
        start: Some(start),
        bed_tilt: [0.0, 0.002, -0.001],
        bed_surface: s,
        ..SimOptions::default()
    };
    let r = kiseki_gcode::sim::run(cfg, &so, prog.as_bytes()).unwrap();
    for l in &r.output {
        println!("{l}");
    }
    r
}

#[test]
fn trident_home_z_tilt_mesh_and_a_heated_print() {
    let cfg = load("trident-octopus-ebb36.kdl");
    let r = print_with(
        &cfg,
        [150.0, 150.0, 30.0],
        bed(150.0, 150.0),
        "Z_TILT_ADJUST\nBED_MESH_CALIBRATE",
    );
    assert!(r.stats.error.is_none(), "{:?}", r.stats.error);
    let out = r.output.join("\n");
    assert!(out.contains("z-tilt: done"), "{out}");
    assert!(out.contains("bed-mesh: point 25/25"), "{out}");
    assert!(out.contains("bed-mesh: applied"), "{out}");
    assert!(!r.state.contains("fault"), "{}", r.state);
}

#[test]
fn ender_home_mesh_and_a_heated_print() {
    let cfg = load("ender3-skr-mini-test-fixture.kdl");
    let r = print_with(&cfg, [30.0, 30.0, 12.0], bed(117.5, 117.5), "G29");
    assert!(r.stats.error.is_none(), "{:?}", r.stats.error);
    let out = r.output.join("\n");
    assert!(out.contains("bed-mesh: applied"), "{out}");
    assert!(!r.state.contains("fault"), "{}", r.state);
}

#[test]
fn mesh_commands_parse() {
    assert_eq!(parse_line("G29").unwrap(), Some(Command::BedMeshCalibrate));
    assert_eq!(
        parse_line("bed_mesh_calibrate ; go").unwrap(),
        Some(Command::BedMeshCalibrate)
    );
    assert_eq!(
        parse_line("BED_MESH_CLEAR").unwrap(),
        Some(Command::BedMeshClear)
    );
    assert!(parse_line("BED_MESH_CALIBRATE PROFILE=x").is_err());
    assert!(parse_line("G29 P1").is_err());
}

#[test]
fn clear_and_refusals_through_gcode() {
    let cfg = load("ender3-skr-mini-test-fixture.kdl");
    let so = SimOptions {
        seed: 2,
        start: Some([30.0, 30.0, 12.0]),
        ..SimOptions::default()
    };
    // Before homing: refused, the program stops there.
    let r = kiseki_gcode::sim::run(&cfg, &so, "G29\n".as_bytes()).unwrap();
    let e = format!("{:?}", r.stats.error);
    assert!(e.contains("not homed") || e.contains("NotHomed"), "{e}");
    let r = kiseki_gcode::sim::run(
        &cfg,
        &so,
        "G28\nBED_MESH_CLEAR\nG29\nBED_MESH_CLEAR\n".as_bytes(),
    )
    .unwrap();
    assert!(r.stats.error.is_none(), "{:?}", r.stats.error);
    let out = r.output.join("\n");
    assert!(
        out.contains("bed-mesh: there was none") && out.contains("bed-mesh: cleared"),
        "{out}"
    );
}
