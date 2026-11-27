// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The G-code subset on the simulated cartesian printer.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_gcode::{GcodeError, Interpreter};
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::{Machine, MachineError, MachineOptions};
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
            clock: Some(kiseki_time::World::new(1)),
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
    it.run_line(&m, "M17", 31).unwrap();
    assert!(matches!(
        it.run_line(&m, "G1 X1", 32),
        Err(GcodeError::Machine { line: 32, .. })
    ));
    assert_eq!(
        it.run_line(&m, "M114", 33).unwrap().unwrap(),
        "X:? Y:? Z:? (not homed: XYZ)"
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

/// Concentric squares, then a zig-zag infill: `n` moves inside
/// 20..200 x 20..200 at 3 mm height.
fn generated_program(n: usize) -> String {
    let mut g = String::from("G28\nG90\nG1 Z3 F600\nG1 X20 Y20 F6000\n");
    let mut k = 0;
    let mut r = 0.0f64;
    // Squares shrinking towards the centre (110, 110).
    while k < n / 2 {
        let (lo, hi) = (20.0 + r, 200.0 - r);
        for (x, y) in [(hi, lo), (hi, hi), (lo, hi), (lo, lo)] {
            g.push_str(&format!("G1 X{x:.3} Y{y:.3}\n"));
            k += 1;
        }
        r = (r + 0.4) % 85.0;
    }
    // Zig-zag lines 0.4 mm apart.
    let mut y = 20.0;
    let mut right = true;
    while k < n {
        let x = if right { 200.0 } else { 20.0 };
        g.push_str(&format!("G1 X{x:.3} Y{y:.3}\nG1 Y{:.3}\n", y + 0.4));
        k += 2;
        y += 0.4;
        if y > 199.0 {
            y = 20.0;
        }
        right = !right;
    }
    g.push_str("M114\n");
    g
}

/// A long motion-only program through the whole stack in virtual time:
/// thousands of moves, each its own stream with the ~100 ms start lead
/// (continuous motion is bean blt-uofd), so the machine time is long; the
/// wall-clock time is only what the CPU needs.
fn long_program(n: usize) {
    let cfg = PrinterConfig::load(
        root().join("printers/ender3-skr-mini.kdl"),
        &LoadOptions {
            board_dirs: vec![root().join("boards")],
        },
    )
    .unwrap();
    let prog = generated_program(n);
    let so = SimOptions {
        start: Some([30.0, 30.0, 4.0]),
        ..SimOptions::default()
    };
    let r = kiseki_gcode::sim::run(&cfg, &so, prog.as_bytes()).unwrap();
    println!("{} moves: {}", n, r.stats);
    println!(
        "final {:?}, physical {:?}, {}",
        r.position, r.physical, r.state
    );
    assert_eq!(r.stats.error, None);
    assert!(r.state.starts_with("ready"), "{}", r.state);
    let p = r.position.map(Option::unwrap);
    for a in 0..3 {
        assert!(
            (p[a] - r.physical[a]).abs() < 0.1,
            "{p:?} vs {:?}",
            r.physical
        );
    }
    assert_eq!(r.output.len(), 1);
    // Every move pays at least the start lead.
    assert!(r.stats.simulated.as_secs_f64() > n as f64 * 0.1);
}

/// 300 moves (about 6 minutes of machine time): in the normal suite.
#[test]
fn generated_program_in_virtual_time() {
    long_program(300);
}

/// 2000 moves (about 38 minutes of machine time, ~20 s wall in a test
/// build): `cargo test -p kiseki-gcode --features sim -- --ignored`.
#[test]
#[ignore = "long: about 20 s wall"]
fn long_generated_program_in_virtual_time() {
    long_program(2000);
}

#[test]
fn heating_program_on_the_simulator() {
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
            clock: Some(kiseki_time::World::new(2)),
            start: Some([30.0, 30.0, 4.0]),
            ..SimOptions::default()
        },
    )
    .unwrap();
    let m = Machine::start(cfg, links, MachineOptions::default()).unwrap();
    let mut it = Interpreter::default();
    // Heaters work on a cold machine with motors released.
    it.run_line(&m, "M104 S50", 1).unwrap();
    it.run_line(&m, "M17", 2).unwrap();
    let prog = std::fs::read_to_string(root().join("printers/heat.gcode")).unwrap();
    let mut out = Vec::new();
    let t0 = m.clock().now();
    it.run(&m, prog.as_bytes(), |s| out.push(s.to_string()))
        .unwrap();
    println!(
        "heat.gcode: {:?} machine time; {out:?}",
        m.clock().elapsed(t0)
    );
    assert_eq!(out.len(), 2);
    assert!(
        out[0].starts_with("T:20") && out[0].contains("/205.0 B:"),
        "{}",
        out[0]
    );
    assert!(
        out[1].contains("/0.0") && !out[1].contains("/205"),
        "{}",
        out[1]
    );
    // The off command is on the wire (link delay 0.2 ms).
    m.clock().sleep(std::time::Duration::from_millis(5));
    let th = sim.device(0).thermal();
    let g = th.lock().unwrap();
    assert!(
        g.plants[0].sensor > 195.0,
        "hotend kept hot through the moves"
    );
    assert!(!g.heater_on[0] && !g.heater_on[1]);
    drop(g);
    assert!(it.run_line(&m, "M104 S300", 40).is_err(), "above max-temp");
}
