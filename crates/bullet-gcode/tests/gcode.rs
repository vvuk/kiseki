// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The G-code subset on the simulated cartesian printer.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use bullet_config::{LoadOptions, PrinterConfig};
use bullet_gcode::{GcodeError, Interpreter};
use bullet_machine::sim::{SimOptions, SimPrinter};
use bullet_machine::{Machine, MachineError, MachineOptions};
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
fn square_program_on_the_simulator() {
    let cfg = PrinterConfig::load(
        root().join("printers/ender3-skr-mini.kdl"),
        &LoadOptions {
            board_dirs: vec![root().join("boards")],
        },
    )
    .unwrap();
    let (sim, links) = SimPrinter::spawn(
        &cfg,
        &SimOptions {
            time_scale: 0.5,
            start: Some([30.0, 30.0, 4.0]),
            ..SimOptions::default()
        },
    )
    .unwrap();
    let m = Machine::start(cfg, links, MachineOptions::default()).unwrap();
    let mut it = Interpreter::default();
    // M17 first; homing is needed before any move.
    it.run_line(&m, "M17", 1).unwrap();
    match it.run_line(&m, "G1 X10", 2) {
        Err(GcodeError::Machine {
            line: 2,
            source: MachineError::NotHomed { .. },
        }) => {}
        r => panic!("{r:?}"),
    }
    let prog = std::fs::read_to_string(root().join("printers/square.gcode")).unwrap();
    let mut out = Vec::new();
    let n = it
        .run(&m, prog.as_bytes(), |s| out.push(s.to_string()))
        .unwrap();
    assert_eq!(n, 17);
    assert_eq!(out, vec!["X:170.0000 Y:160.0000 Z:8.0000".to_string()]);
    let phys = sim.toolhead();
    assert!(
        (phys[0] - 170.0).abs() < 1e-9
            && (phys[1] - 160.0).abs() < 1e-9
            && (phys[2] - 8.0).abs() < 1e-9,
        "{phys:?}"
    );
    // M84 releases and loses homing; then moves are refused again.
    it.run_line(&m, "M84", 30).unwrap();
    assert!(matches!(
        it.run_line(&m, "M17", 31)
            .and_then(|_| it.run_line(&m, "G1 X1", 32)),
        Err(GcodeError::Machine { line: 32, .. })
    ));
    assert_eq!(
        it.run_line(&m, "M114", 33).unwrap().unwrap(),
        "X:170.0000 Y:160.0000 Z:8.0000 (not homed: XYZ)"
    );
    // Parse errors name the line.
    match it.run_line(&m, "G1 X1 E3", 34) {
        Err(GcodeError::Parse { line: 34, msg }) => assert!(msg.contains("extrusion"), "{msg}"),
        r => panic!("{r:?}"),
    }
    m.shutdown().unwrap();
    drop(m);
    sim.stop();
}
