// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Shared helpers for the machine tests.
#![allow(
    dead_code,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    missing_docs
)]

use kiseki_config::{Axis, LoadOptions, PrinterConfig};
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::*;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

pub fn opts() -> LoadOptions {
    LoadOptions {
        // Helper tests write temporary configs: bare ids found via `--board-dir`.
        board_dirs: vec![root().join("configs/boards")],
        ..Default::default()
    }
}

pub fn config(name: &str) -> PrinterConfig {
    kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            root()
                .join(if name.starts_with("corexy") || name.starts_with("sovol") {
                    "configs/sim"
                } else {
                    "configs/printers"
                })
                .join(name),
            &opts(),
        )
        .unwrap(),
    )
}

/// An example printer without its `neopixel` nodes: for a test that pins a
/// recorded wire stream, whose request boundaries move with the bring-up
/// traffic (the LED chain adds a few round trips at connect).
pub fn config_without_neopixels(test: &str, name: &str) -> PrinterConfig {
    let text = std::fs::read_to_string(
        root()
            .join(if name.starts_with("corexy") || name.starts_with("sovol") {
                "configs/sim"
            } else {
                "configs/printers"
            })
            .join(name),
    )
    .unwrap();
    let mut out = String::new();
    let mut skipping = false;
    for line in text.lines() {
        if line.starts_with("neopixel ") {
            skipping = !line.trim_end().ends_with('}');
            continue;
        }
        if skipping {
            skipping = line != "}";
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    assert!(!out.contains("\nneopixel "), "a neopixel node is left");
    config_text(test, &out)
}

/// A config from text, written next to the example printers' boards.
pub fn config_text(test: &str, text: &str) -> PrinterConfig {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("machine-{test}"));
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("printer.kdl");
    std::fs::write(&f, text).unwrap();
    let mut o = opts();
    o.board_dirs.push(root().join("configs/sim"));
    kiseki_machine::sim::with_model_calibration(PrinterConfig::load(&f, &o).unwrap())
}

pub fn sim_opts(start: [f64; 3]) -> SimOptions {
    SimOptions {
        // Each test its own virtual-time world (created on the test thread).
        clock: Some(kiseki_time::World::new(1)),
        start: Some(start),
        delay: vec![Duration::from_micros(300), Duration::from_micros(800)],
        ..SimOptions::default()
    }
}

pub fn bring_up(cfg: &PrinterConfig, so: &SimOptions) -> (Machine, SimPrinter) {
    let (sim, links) = SimPrinter::spawn(cfg, so).unwrap();
    let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
    assert_eq!(m.state(), State::Configured);
    m.enable().unwrap();
    assert_eq!(m.state(), State::Ready);
    (m, sim)
}

pub fn spm(cfg: &PrinterConfig, axis: Axis) -> f64 {
    cfg.steppers
        .iter()
        .find(|s| s.role.moves(axis))
        .unwrap()
        .steps_per_mm()
}

/// The Ender 3 example with its Z homing on the Z-STOP switch instead of
/// the eddy probe (two approaches, no `xy-position`), for the tests of
/// switch homing. Without the `bed-mesh` (it needs Z homing at an
/// `xy-position`).
pub fn ender_z_switch() -> String {
    let t = std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini.kdl")).unwrap();
    let i = t.find("\nbed-mesh {").unwrap();
    let j = i + t[i..].find("\n}\n").unwrap() + 3;
    let t = format!("{}{}", &t[..i], &t[j..]);
    assert!(t.contains("endstop eddy-probe=\"eddy\"") && t.contains("xy-position 117.5 117.5"));
    t.replace(
        "endstop eddy-probe=\"eddy\"",
        "endstop \"main:Z-STOP\" trigger=\"high\"",
    )
    .replace("xy-position 117.5 117.5", "second-speed 1")
    .replace(
        "home-trigger-height 2",
        "home-trigger-height 2\n    calibration-xy 117.5 117.5",
    )
}
