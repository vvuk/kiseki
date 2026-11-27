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

/// One test at a time per binary: each runs several simulators and
/// real-time checks.
pub static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub fn serial() -> std::sync::MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

pub fn opts() -> LoadOptions {
    LoadOptions {
        board_dirs: vec![root().join("boards")],
    }
}

pub fn config(name: &str) -> PrinterConfig {
    PrinterConfig::load(root().join("printers").join(name), &opts()).unwrap()
}

/// A config from text, written next to the example printers' boards.
pub fn config_text(test: &str, text: &str) -> PrinterConfig {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("machine-{test}"));
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("printer.kdl");
    std::fs::write(&f, text).unwrap();
    let mut o = opts();
    o.board_dirs.push(root().join("printers/boards"));
    PrinterConfig::load(&f, &o).unwrap()
}

pub fn sim_opts(start: [f64; 3]) -> SimOptions {
    SimOptions {
        time_scale: 0.5,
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
        .find(|s| s.axis == axis)
        .unwrap()
        .steps_per_mm()
}
