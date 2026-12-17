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
    let cfg = kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"),
            &LoadOptions {
                board_dirs: Vec::new(),
                ..Default::default()
            },
        )
        .unwrap(),
    );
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
    let prog = std::fs::read_to_string(root().join("data/test-data/square.gcode")).unwrap();
    let mut out = Vec::new();
    let n = it
        .run(&m, prog.as_bytes(), |s| out.push(s.to_string()))
        .unwrap();
    assert_eq!(n, 17);
    assert_eq!(
        out,
        vec!["X:170.0000 Y:160.0000 Z:8.0000 E:0.0000".to_string()]
    );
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
        "X:? Y:? Z:? E:0.0000 (not homed: XYZ)"
    );
    // Parse errors name the line.
    match it.run_line(&m, "G1 X1 Q3", 34) {
        Err(GcodeError::Parse { line: 34, msg }) => {
            assert!(msg.contains("unsupported word"), "{msg}")
        }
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
/// thousands of moves streamed continuously (the zig-zag stops at its
/// sharp corners); the wall-clock time is only what the CPU needs.
fn long_program(n: usize) {
    let cfg = kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"),
            &LoadOptions {
                board_dirs: Vec::new(),
                ..Default::default()
            },
        )
        .unwrap(),
    );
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
    let cfg = kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"),
            &LoadOptions {
                board_dirs: Vec::new(),
                ..Default::default()
            },
        )
        .unwrap(),
    );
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
    let prog = std::fs::read_to_string(root().join("data/test-data/heat.gcode")).unwrap();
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
    // Targets above `max-target` (hotend 260, bed 110) are refused by
    // every heating command; the value itself is accepted.
    for l in ["M104 S261", "M109 S261", "M140 S111", "M190 S111"] {
        assert!(it.run_line(&m, l, 40).is_err(), "{l}: above max-target");
    }
    it.run_line(&m, "M104 S260", 41).unwrap();
    it.run_line(&m, "M140 S110", 42).unwrap();
    assert!(it.run_line(&m, "M104 S300", 43).is_err(), "above max-temp");
}

/// The hand-written slicer-style file: extrusion (M82, then M83), G92 for
/// E and for X/Y, retractions, M220, G4, M400, unknown thermal and fan
/// lines executed and M73 skipped under the default policy, and the error
/// policy stopping at M73.
#[test]
fn small_slicer_style_print_with_extrusion() {
    let cfg = kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"),
            &LoadOptions {
                board_dirs: Vec::new(),
                ..Default::default()
            },
        )
        .unwrap(),
    );
    let (sim, links) = SimPrinter::spawn(
        &cfg,
        &SimOptions {
            clock: Some(kiseki_time::World::new(3)),
            start: Some([30.0, 30.0, 4.0]),
            ..SimOptions::default()
        },
    )
    .unwrap();
    let m = Machine::start(cfg, links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    let prog = std::fs::read_to_string(root().join("data/test-data/small-print.gcode")).unwrap();
    // Error policy: stops at the first unknown command (M73, line 6).
    let mut strict = Interpreter {
        unknown: kiseki_gcode::UnknownPolicy::Error,
        ..Interpreter::default()
    };
    let r = strict.run(&m, prog.as_bytes(), |_| {});
    assert!(
        matches!(&r, Err(GcodeError::Machine { line: 6, source }) if source.to_string().contains("M73")),
        "{r:?}"
    );
    // Default (harmless list): M73 is skipped with a note; heating, the
    // waits and the fan lines run (the cold-extrusion guard passes after
    // M109).
    let mut it = Interpreter::default();
    let mut out = Vec::new();
    it.run(&m, prog.as_bytes(), |s| out.push(s.to_string()))
        .unwrap();
    let notes = out.iter().filter(|s| s.starts_with("note")).count();
    assert_eq!(notes, 1, "{out:?}");
    assert_eq!(it.skipped, 1);
    // M114 after `G92 X0 Y0` at machine (52, 56): logical X20 Y20 is
    // machine (72, 76).
    let m114 = out.iter().find(|s| s.starts_with("X:")).unwrap();
    // E (M83 from 5.0): 4 x 1.33 + 1.2 x 3 + 0.07 x 2 - 0.8 + 0.8 + 4 x 1.33 = 14.38.
    assert_eq!(m114, "X:20.0000 Y:20.0000 Z:0.4000 E:19.3800", "{out:?}");
    let ei = m.config().extruder.as_ref().unwrap().stepper;
    let espm = m.config().steppers[ei].steps_per_mm();
    let q = m.queued_pose().unwrap();
    assert!((q[3] - 18.38).abs() <= 0.5 / espm, "{q:?}");
    let phys = sim.toolhead();
    assert!(
        (phys[1] - 76.0).abs() < 1e-9 && (phys[2] - 0.4).abs() < 1e-9,
        "{phys:?}"
    );
    assert_eq!(sim.motor_steps()[ei], (18.38 * espm).round() as i64);
    m.shutdown().unwrap();
    drop(m);
    sim.stop();
}

/// M82/M83 with M221 changes, G92 E resets, retractions and G91 in the
/// middle: the machine's filament follows the G-code's E times the flow
/// factor of each extruding move; G90 does not cancel M83.
#[test]
fn e_modes_flow_and_resets() {
    let cfg = kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"),
            &LoadOptions {
                board_dirs: Vec::new(),
                ..Default::default()
            },
        )
        .unwrap(),
    );
    let (sim, links) = SimPrinter::spawn(
        &cfg,
        &SimOptions {
            clock: Some(kiseki_time::World::new(5)),
            start: Some([30.0, 30.0, 4.0]),
            ..SimOptions::default()
        },
    )
    .unwrap();
    let m = Machine::start(cfg, links, MachineOptions::default()).unwrap();
    // Motion only: the hotend stays cold.
    m.set_extrusion_guard(std::sync::Arc::new(kiseki_machine::AllowExtrusion));
    m.enable().unwrap();
    let prog = "G28\nG1 Z1 F600\nG1 X20 Y20 F6000\nM82\nG92 E0\n\
        G1 X30 E1.0\n\
        M221 S50\nG1 X40 E2.0\n\
        G1 E1.5 F2400\n\
        G1 E2.0\n\
        M221 S200\nG1 X50 E3.0\n\
        G92 E0\nM221 S100\nG1 X60 E1.0\n\
        M83\nG1 X70 E1.0\nG91\nG1 Z0.4\nG90\nG1 X80 E0.5\n\
        M221 S50\nG1 X90 E1.0\nM82\nG1 X200 E9.0\nM400\n";
    let mut it = Interpreter::default();
    it.run(&m, prog.as_bytes(), |_| {}).unwrap();
    // 1.0 + 0.5 (50 %) - 0.5 + 0.5 (retract/unretract unscaled) + 2.0
    // (200 %) + 1.0 (after G92 E0) + 1.0 (M83) + 0.5 (G90 kept M83)
    // + 0.5 (50 %) + (9.0 - 3.5) x 0.5 (M82 again from G-code E 3.5, 50 %)
    // = 9.25.
    let want = 1.0 + 0.5 - 0.5 + 0.5 + 2.0 + 1.0 + 1.0 + 0.5 + 0.5 + 5.5 * 0.5;
    let e = m.queued_pose().unwrap()[3];
    assert!((e - want).abs() < 1e-9, "machine E {e} vs {want}");
    assert!((it.e - 9.0).abs() < 1e-12, "G-code E {}", it.e);
    m.shutdown().unwrap();
    drop(m);
    sim.stop();
}

/// The generated test print runs under the default unknown-command policy
/// (its progress and display lines are harmless).
#[test]
fn generated_test_print_runs_with_the_default_policy() {
    let cfg = kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"),
            &LoadOptions {
                board_dirs: Vec::new(),
                ..Default::default()
            },
        )
        .unwrap(),
    );
    // The first 3000 lines (about a third of a layer and more).
    let prog: String = std::fs::read_to_string(root().join("data/test-data/test-print.gcode"))
        .unwrap()
        .lines()
        .take(3000)
        .map(|l| format!("{l}\n"))
        .collect();
    let so = SimOptions {
        start: Some([150.0, 150.0, 10.0]),
        ..SimOptions::default()
    };
    let r = kiseki_gcode::sim::run(&cfg, &so, prog.as_bytes()).unwrap();
    println!("{}; least queued {:?} s", r.stats, r.motion.min_buffered);
    assert_eq!(r.stats.error, None);
    for b in &r.motion.min_buffered {
        assert!(
            *b >= 0.1,
            "least queued time {b} s below the 100 ms guarantee"
        );
    }
}

/// FORCE_MOVE (user decision 2026-12-02): moves unhomed axes, no limit
/// check, every moved axis unhomed afterwards (a normal move is then
/// refused until it is homed again).
#[test]
fn force_move_moves_unhomed_and_unhomes() {
    let cfg = kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"),
            &LoadOptions::default(),
        )
        .unwrap(),
    );
    let (sim, links) = SimPrinter::spawn(
        &cfg,
        &SimOptions {
            clock: Some(kiseki_time::World::new(1)),
            start: Some([30.0, 30.0, 40.0]),
            ..SimOptions::default()
        },
    )
    .unwrap();
    let m = Machine::start(cfg, links, MachineOptions::default()).unwrap();
    let mut it = Interpreter::default();
    it.run_line(&m, "M17", 1).unwrap();
    let z0 = sim.toolhead()[2];
    let r = it.run_line(&m, "FORCE_MOVE Z=-25", 2).unwrap();
    assert!(r.unwrap().contains("force-move"));
    assert!((z0 - sim.toolhead()[2] - 25.0).abs() < 0.01);
    it.run_line(&m, "G28 X Y", 3).unwrap();
    // A G92 offset applies while homed; a refused force-move keeps both.
    it.run_line(&m, "G92 X20", 3).unwrap();
    assert!(it.run_line(&m, "FORCE_MOVE X=1e300", 3).is_err());
    assert!(m.homed()[0]);
    let p0 = it.run_line(&m, "M114", 3).unwrap().unwrap();
    it.run_line(&m, "FORCE_MOVE X=-10 Y=5", 4).unwrap();
    assert!(!m.homed()[0] && !m.homed()[1]);
    match it.run_line(&m, "G1 X10", 5) {
        Err(GcodeError::Machine {
            source: MachineError::NotHomed { .. },
            ..
        }) => {}
        r => panic!("{r:?}"),
    }
    // The moved axes lost their offset with the homing.
    it.run_line(&m, "G28 X Y", 4).unwrap();
    assert_ne!(p0, it.run_line(&m, "M114", 4).unwrap().unwrap());
    drop(m);
    sim.stop();
}

/// The Ender 3 test fixture with X sensorless (shared UART), spawned at
/// `start` and brought up.
fn stall_x_printer(name: &str, start: [f64; 3]) -> (Machine, SimPrinter) {
    let t =
        std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
            .unwrap()
            .replace("jumper \"X-DIAG\" off", "jumper \"X-DIAG\" on")
            .replacen(
                "endstop \"main:X-STOP\" trigger=\"high\"",
                "endstop stall=\"stepper-x\" threshold=60",
                1,
            )
            .replacen("        second-speed 5\n", "", 1);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("printer.kdl");
    std::fs::write(&f, t).unwrap();
    let cfg = kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            &f,
            &LoadOptions {
                board_dirs: vec![root().join("configs/boards")],
                ..Default::default()
            },
        )
        .unwrap(),
    );
    let (sim, links) = SimPrinter::spawn(
        &cfg,
        &SimOptions {
            clock: Some(kiseki_time::World::new(1)),
            start: Some(start),
            ..SimOptions::default()
        },
    )
    .unwrap();
    (
        Machine::start(cfg, links, MachineOptions::default()).unwrap(),
        sim,
    )
}

/// A refused `STALLGUARD_TUNE` (and a refused `FORCE_MOVE`) on an unhomed
/// axis leaves the G-code layer's G92 offset as it was.
#[test]
fn refused_stallguard_tune_on_an_unhomed_axis_keeps_the_offset() {
    let (m, sim) = stall_x_printer("gcode-stallguard-refused", [100.0, 100.0, 50.0]);
    let mut it = Interpreter::default();
    it.run_line(&m, "M17", 1).unwrap();
    it.run_line(&m, "G92 X50", 2).unwrap();
    let before = it.logical(&m.queued_pose().unwrap(), 0);
    match it.run_line(&m, "STALLGUARD_TUNE AXIS=X", 3) {
        Err(GcodeError::Machine {
            source: MachineError::Refused(t),
            ..
        }) => assert!(t.contains("X is not homed"), "{t}"),
        r => panic!("{r:?}"),
    }
    assert_eq!(it.logical(&m.queued_pose().unwrap(), 0), before);
    assert!(it.run_line(&m, "FORCE_MOVE X=1e300", 4).is_err());
    assert_eq!(it.logical(&m.queued_pose().unwrap(), 0), before);
    // A force-move that ran resets the moved axis's offset.
    it.run_line(&m, "FORCE_MOVE X=5", 5).unwrap();
    let q = m.queued_pose().unwrap();
    assert_eq!(it.logical(&q, 0), q[0]);
    let _ = m.shutdown();
    drop(m);
    sim.stop();
}

/// `STALLGUARD_TUNE` on the Ender 3 with X sensorless (shared UART): the
/// reply has the SG_RESULT summary and a suggested threshold, X is unhomed
/// afterwards (M114 says so), and a parse error names the usage.
#[test]
fn stallguard_tune_replies_with_the_summary_and_a_suggestion() {
    let (m, sim) = stall_x_printer("gcode-stallguard-tune", [30.0, 30.0, 4.0]);
    let mut it = Interpreter::default();
    it.run_line(&m, "M17", 1).unwrap();
    it.run_line(&m, "G28 X", 2).unwrap();
    let r = it
        .run_line(&m, "STALLGUARD_TUNE AXIS=X DISTANCE=80", 3)
        .unwrap()
        .unwrap();
    assert!(
        r.starts_with(
            "stallguard-tune X: stepper `stepper-x` at 50.0 mm/s, moved 80.00 of 80.00 mm"
        ),
        "{r}"
    );
    assert!(r.contains("SG_RESULT at speed: "), "{r}");
    assert!(
        r.contains("threshold=60 now: DIAG fires at SG_RESULT <= 120 (below the lowest reading)"),
        "{r}"
    );
    assert!(r.contains("suggested: threshold="), "{r}");
    assert!(
        (sim.toolhead()[0] - 85.0).abs() < 0.05,
        "{:?}",
        sim.toolhead()
    );
    let p = it.run_line(&m, "M114", 4).unwrap().unwrap();
    assert!(p.contains("not homed: X"), "{p}");
    match it.run_line(&m, "STALLGUARD_TUNE DISTANCE=10", 5) {
        Err(GcodeError::Parse { line: 5, msg }) => {
            assert!(msg.contains("AXIS is required"), "{msg}")
        }
        r => panic!("{r:?}"),
    }
    let _ = m.shutdown();
    drop(m);
    sim.stop();
}

/// `STALLGUARD_TUNE` on the Trident (CoreXY, both belt motors turn for an
/// X move): a run that ends at its planned end keeps Y homed and its G92
/// offset; a run that stalls at the X end unhomes Y as well (the reply says
/// so) and clears Y's offset with X's.
#[test]
fn stallguard_tune_on_corexy_clears_the_other_axis_offset_only_after_a_stall() {
    let cfg = kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            root().join("configs/printers/trident-manta-ebb36.kdl"),
            &LoadOptions {
                board_dirs: Vec::new(),
                ..Default::default()
            },
        )
        .unwrap(),
    );
    let (sim, links) = SimPrinter::spawn(
        &cfg,
        &SimOptions {
            clock: Some(kiseki_time::World::new(1)),
            start: Some([150.0, 150.0, 100.0]),
            ..SimOptions::default()
        },
    )
    .unwrap();
    // The simulated X end is the homing end only.
    let dir = match cfg
        .axis(kiseki_config::Axis::X)
        .homing
        .as_ref()
        .unwrap()
        .direction
    {
        kiseki_config::Direction::Min => -1,
        kiseki_config::Direction::Max => 1,
    };
    let m = Machine::start(cfg, links, MachineOptions::default()).unwrap();
    let mut it = Interpreter::default();
    it.run_line(&m, "M17", 1).unwrap();
    it.run_line(&m, "G28 Y", 2).unwrap();
    it.run_line(&m, "G92 Y10", 3).unwrap();
    let y = |it: &Interpreter| it.logical(&m.queued_pose().unwrap(), 1);
    assert!((y(&it) - 10.0).abs() < 1e-6, "{}", y(&it));
    // Clean end: Y keeps its homing and its offset.
    let r = it
        .run_line(
            &m,
            &format!("STALLGUARD_TUNE AXIS=X DISTANCE={}", -dir * 100),
            4,
        )
        .unwrap()
        .unwrap();
    assert!(!r.contains("also unhomed"), "{r}");
    assert_eq!(m.homed(), [false, true, false]);
    assert!((y(&it) - 10.0).abs() < 1e-6, "Y offset kept: {}", y(&it));
    // Stall at the X end: Y unhomed, its offset cleared.
    let r = it
        .run_line(
            &m,
            &format!("STALLGUARD_TUNE AXIS=X DISTANCE={}", dir * 280),
            5,
        )
        .unwrap()
        .unwrap();
    assert!(r.contains("DIAG fired after"), "{r}");
    assert!(r.contains("Y also unhomed"), "{r}");
    assert_eq!(m.homed(), [false, false, false]);
    let q = m.queued_pose().unwrap();
    assert_eq!(it.logical(&q, 1), q[1], "Y offset cleared");
    let _ = m.shutdown();
    drop(m);
    sim.stop();
}

/// The Ender 3 test fixture with a Z switch instead of the eddy probe (no
/// bed mesh), `edit` applied to the loaded config, spawned and brought up.
fn ender_z_switch_printer(
    name: &str,
    edit: impl FnOnce(&mut PrinterConfig),
) -> (Machine, SimPrinter, PrinterConfig) {
    let t =
        std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
            .unwrap();
    assert!(
        t.contains("    scan-height 2.5 "),
        "fixture's scan-height changed"
    );
    let i = t.find("\nbed-mesh {").unwrap();
    let j = i + t[i..].find("\n}\n").unwrap() + 3;
    let t = format!("{}{}", &t[..i], &t[j..])
        .replace(
            "endstop eddy-probe=\"eddy\"",
            "endstop \"main:Z-STOP\" trigger=\"high\"",
        )
        .replace("xy-position 117.5 117.5", "second-speed 1")
        // A switch Z endstop: the probing height is `lift`.
        .replace("    scan-height 2.5 ", "    lift 2.5 ")
        .replace(
            "home-trigger-height 2",
            "home-trigger-height 2\n    calibration-xy 117.5 117.5",
        );
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("printer.kdl");
    std::fs::write(&f, t).unwrap();
    let mut cfg = kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            &f,
            &LoadOptions {
                board_dirs: vec![root().join("configs/boards")],
                ..Default::default()
            },
        )
        .unwrap(),
    );
    edit(&mut cfg);
    let (sim, links) = SimPrinter::spawn(
        &cfg,
        &SimOptions {
            clock: Some(kiseki_time::World::new(1)),
            start: Some([100.0, 100.0, 50.0]),
            ..SimOptions::default()
        },
    )
    .unwrap();
    let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
    (m, sim, cfg)
}

fn endstop_input(cfg: &PrinterConfig, axis: kiseki_config::Axis) -> usize {
    usize::from(cfg.axis(axis).endstop.as_ref().unwrap().index)
}

/// A G28 that fails after it moved (user decision 2026-12-06) unhomes
/// every axis, and every axis it unhomed loses its G92 offset and Z its
/// hop, as after a failed `STALLGUARD_TUNE`: here `G28 X` misses its
/// trigger, Y and Z were not named.
#[test]
fn failed_g28_clears_the_offsets_of_every_unhomed_axis() {
    let (m, sim, cfg) = ender_z_switch_printer("gcode-g28-fail", |_| {});
    let mut it = Interpreter::default();
    it.run_line(&m, "M17", 1).unwrap();
    it.run_line(&m, "G28", 2).unwrap();
    it.run_line(&m, "G92 X10 Y20 Z5", 3).unwrap();
    assert!(it.offset[..3].iter().all(|o| *o != 0.0), "{:?}", it.offset);
    it.hop = 0.4;
    sim.device(0).set_input(
        endstop_input(&cfg, kiseki_config::Axis::X),
        kiseki_sim::InputSource::Level(false),
    );
    match it.run_line(&m, "G28 X", 4) {
        Err(GcodeError::Machine {
            source: MachineError::Homing { .. },
            ..
        }) => {}
        r => panic!("{r:?}"),
    }
    assert_eq!(m.homed(), [false; 3]);
    assert_eq!(&it.offset[..3], &[0.0; 3]);
    assert_eq!(it.offset_applied, [0.0; 3]);
    assert_eq!(it.hop, 0.0);
    let _ = m.shutdown();
    drop(m);
    sim.stop();
}

/// `G28` with the motors released (no `M17`) turns them on and homes.
#[test]
fn g28_with_released_motors_enables_and_homes() {
    let (m, sim, _) = ender_z_switch_printer("gcode-g28-released", |_| {});
    assert_eq!(m.state(), kiseki_machine::State::Configured);
    let mut it = Interpreter::default();
    it.run_line(&m, "G28", 1).unwrap();
    assert_eq!(m.state(), kiseki_machine::State::Ready);
    assert_eq!(m.homed(), [true; 3]);
    let _ = m.shutdown();
    drop(m);
    sim.stop();
}

/// A faulted machine still refuses `G28`.
#[test]
fn g28_on_a_faulted_machine_is_still_refused() {
    let (m, sim, _) = ender_z_switch_printer("gcode-g28-faulted", |_| {});
    let mut it = Interpreter::default();
    it.run_line(&m, "M17", 1).unwrap();
    m.halt("test fault");
    assert!(matches!(
        it.run_line(&m, "G28", 2),
        Err(GcodeError::Machine {
            source: MachineError::Faulted(_),
            ..
        })
    ));
    let _ = m.shutdown();
    drop(m);
    sim.stop();
}

/// Multi-axis: `G28 X Y` where X (unhomed before, with a G92 offset) homes
/// and Y then fails: X is unhomed again and loses its offset, as do Y
/// and Z (homed before, Z not named).
#[test]
fn failed_g28_on_the_second_axis_clears_the_first_axis_offset() {
    let (m, sim, cfg) = ender_z_switch_printer("gcode-g28-second", |_| {});
    let mut it = Interpreter::default();
    it.run_line(&m, "M17", 1).unwrap();
    it.run_line(&m, "G28 Y Z", 2).unwrap();
    it.run_line(&m, "G92 X10 Y20 Z5", 3).unwrap();
    assert!(it.offset[..3].iter().all(|o| *o != 0.0), "{:?}", it.offset);
    sim.device(0).set_input(
        endstop_input(&cfg, kiseki_config::Axis::Y),
        kiseki_sim::InputSource::Level(false),
    );
    assert!(it.run_line(&m, "G28 X Y", 4).is_err());
    assert!(
        sim.truths()
            .iter()
            .any(|t| t.axis == kiseki_config::Axis::X),
        "X homed before Y failed"
    );
    assert_eq!(m.homed(), [false; 3]);
    assert_eq!(&it.offset[..3], &[0.0; 3]);
    let _ = m.shutdown();
    drop(m);
    sim.stop();
}

/// A G28 refused before anything moved changes nothing: homed state, G92
/// offsets and the hop (Z not named) stay as they were.
#[test]
fn refused_g28_keeps_every_offset() {
    let (m, sim, _) = ender_z_switch_printer("gcode-g28-refused", |cfg| {
        // X's approach is far too long to queue whole: refused by its plan.
        cfg.axes[0].homing.as_mut().unwrap().speed = 0.001;
    });
    let mut it = Interpreter::default();
    it.run_line(&m, "M17", 1).unwrap();
    it.run_line(&m, "G28 Y Z", 2).unwrap();
    it.run_line(&m, "G92 X10 Y20 Z5", 3).unwrap();
    it.hop = 0.4;
    let before = it.offset;
    match it.run_line(&m, "G28 X Y", 4) {
        Err(GcodeError::Machine {
            source: MachineError::Refused(_),
            ..
        }) => {}
        r => panic!("{r:?}"),
    }
    assert_eq!(m.homed(), [false, true, true]);
    assert_eq!(it.offset, before);
    assert_eq!(it.hop, 0.4);
    let _ = m.shutdown();
    drop(m);
    sim.stop();
}

/// How a fault cuts a running `G28 X` approach in
/// [`g28_cut_mid_approach_by_a_fault`].
#[derive(Clone, Copy, Debug)]
enum Cut {
    Abort,
    LinkLoss,
    DeviceHalt,
}

/// `G28 Y Z` (X stays unhomed), `G92 X10 Y20 Z5`, a hop, then `G28 X` cut
/// mid-approach by a fault: every axis is unhomed and loses its offset,
/// applied offset and hop, X included (named, unhomed before). A fault
/// counts as motion even when it comes before the approach reported back.
fn g28_cut_mid_approach_by_a_fault(cut: Cut) {
    let (m, sim, cfg) = ender_z_switch_printer(&format!("gcode-g28-cut-{cut:?}"), |_| {});
    let mut it = Interpreter::default();
    it.run_line(&m, "M17", 1).unwrap();
    it.run_line(&m, "G28 Y Z", 2).unwrap();
    it.run_line(&m, "G92 X10 Y20 Z5", 3).unwrap();
    assert!(it.offset[..3].iter().all(|o| *o != 0.0), "{:?}", it.offset);
    it.hop = 0.4;
    sim.device(0).set_input(
        endstop_input(&cfg, kiseki_config::Axis::X),
        kiseki_sim::InputSource::Level(false),
    );
    let r = std::thread::scope(|s| {
        let h = m
            .clock()
            .spawn_scoped(s, "g28", || it.run_line(&m, "G28 X", 4).map_err(Box::new))
            .unwrap();
        m.clock().sleep(std::time::Duration::from_millis(300));
        match cut {
            Cut::Abort => m.abort(),
            Cut::LinkLoss => sim.device(0).mute(true),
            Cut::DeviceHalt => sim.device(0).halt_device(),
        }
        let r = h.join().unwrap();
        sim.device(0).mute(false);
        r
    });
    match r.map_err(|e| *e) {
        Err(GcodeError::Machine {
            source: MachineError::Faulted(_),
            ..
        }) => {}
        r => panic!("{r:?}"),
    }
    assert_eq!(m.homed(), [false; 3]);
    assert_eq!(&it.offset[..3], &[0.0; 3], "{cut:?}");
    assert_eq!(it.offset_applied, [0.0; 3], "{cut:?}");
    assert_eq!(it.hop, 0.0, "{cut:?}");
    let _ = m.shutdown();
    drop(m);
    sim.stop();
}

#[test]
fn g28_aborted_mid_approach_clears_every_offset() {
    g28_cut_mid_approach_by_a_fault(Cut::Abort);
}

#[test]
fn g28_cut_by_a_link_loss_clears_every_offset() {
    g28_cut_mid_approach_by_a_fault(Cut::LinkLoss);
}

#[test]
fn g28_cut_by_a_device_halt_clears_every_offset() {
    g28_cut_mid_approach_by_a_fault(Cut::DeviceHalt);
}
