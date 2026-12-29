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
use std::time::Duration;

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

/// A Sovol Zero config with `nodes` added.
fn load_with(name: &str, nodes: &str) -> Result<PrinterConfig, String> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = std::env::temp_dir().join(format!("kiseki-home-axis-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("top.kdl");
    let text = format!("format-version 1\ninclude \"sovol-zero.kdl\"\n{nodes}\n");
    std::fs::write(&file, text).unwrap();
    let opts = LoadOptions {
        board_dirs: vec![root.join("configs/boards")],
        include_dirs: vec![root.join("configs/printers")],
        ..Default::default()
    };
    let r = PrinterConfig::load(&file, &opts).map_err(|e| e.to_string());
    std::fs::remove_dir_all(&dir).unwrap();
    r
}

fn machine(cfg: PrinterConfig) -> (Machine, SimPrinter) {
    let cfg = with_model_calibration(cfg);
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
    (m, sim)
}

/// The axis is a bare word in a macro body too; the command checks it.
#[test]
fn a_macro_homes_with_home_axis() {
    let cfg = load_with(
        "body",
        r#"
gcode-macro "HOME_TAP" {
    param "FIRST" type="string" default="X"
    gcode """
        HOME_AXIS {FIRST}
        home_axis Y
        HOME_AXIS Z METHOD=tap
        """
}
gcode-macro "HOME_NO_AXIS" { gcode "HOME_AXIS Q"; }
"#,
    )
    .unwrap();
    let (m, sim) = machine(cfg);
    let mut it = Interpreter::default();
    let e = it.run_line(&m, "HOME_NO_AXIS", 1).unwrap_err();
    assert!(e.to_string().contains("no axis `Q`"), "{e}");
    it.run_line(&m, "HOME_TAP", 1).unwrap();
    assert_eq!(m.homed(), [true; 3]);
    assert!(sim.min_nozzle_gap() < -0.03, "{}", sim.min_nozzle_gap());
}

/// `HOME_AXIS` under its new name takes its axis in a body, and so does a
/// call of an override that hands on `{args}`; one without `{args}` takes
/// `KEY=VALUE` only.
#[test]
fn an_overridden_home_axis_takes_its_axis_in_a_macro() {
    let cfg = load_with(
        "override",
        r#"
gcode-macro "CALLS_IT" { gcode "HOME_AXIS X"; }
gcode-macro "HOME_AXIS" rename-previous="HOME_AXIS_BASE" { gcode "HOME_AXIS_BASE {args}"; }
gcode-macro "CALLS_BASE" { gcode "HOME_AXIS_BASE Y"; }
"#,
    )
    .unwrap();
    let (m, _sim) = machine(cfg);
    let mut it = Interpreter::default();
    it.run_line(&m, "CALLS_IT", 1).unwrap();
    assert_eq!(m.homed(), [true, false, false]);
    it.run_line(&m, "CALLS_BASE", 1).unwrap();
    assert_eq!(m.homed(), [true, true, false]);
    let e = load_with(
        "refused",
        r#"
gcode-macro "HOME_AXIS" rename-previous="HOME_AXIS_BASE" { gcode "HOME_AXIS_BASE X"; }
gcode-macro "CALLS_IT" { gcode "HOME_AXIS X"; }
"#,
    )
    .unwrap_err();
    assert!(e.contains("HOME_AXIS: `X` is not KEY=VALUE"), "{e}");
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

/// The G92 offsets and the live offset after a `PROBE METHOD=tap` that fails:
/// kept with the nozzle back up, dropped with every axis unhomed because the
/// nozzle could not be lifted.
#[test]
fn a_failed_tap_drops_the_offsets_only_with_the_homing() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for stuck in [false, true] {
        let mut cfg = with_model_calibration(
            PrinterConfig::load(
                root.join("configs/printers/sovol-zero.kdl"),
                &LoadOptions::default(),
            )
            .unwrap(),
        );
        // The trigger never fires.
        let probe = cfg.eddy_probe.as_mut().unwrap();
        probe.tap.as_mut().unwrap().sensitivity = 10_000.0;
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
        for line in ["G28", "G1 X70 Y70 Z5 F6000", "G92 X0 Y0"] {
            it.run_line(&m, line, 1).unwrap();
        }
        let x = |it: &mut Interpreter| -> f64 {
            let t = it.run_line(&m, "M114", 1).unwrap().unwrap();
            let t = t.split_once("X:").unwrap().1;
            t.split_whitespace().next().unwrap().parse().unwrap()
        };
        assert!(x(&mut it).abs() < 0.02);
        let clock = m.clock().clone();
        let r = std::thread::scope(|s| {
            let watch = clock
                .spawn_scoped(s, "watch", || {
                    for _ in 0..600_000 {
                        if stuck && sim.nozzle_gap().unwrap() < 0.8 {
                            for (a, b) in (0..8).map_while(|d| sim.jitter(d)) {
                                a.set(Duration::from_millis(12));
                                b.set(Duration::from_millis(12));
                            }
                            return;
                        }
                        if !stuck {
                            return;
                        }
                        clock.sleep(Duration::from_millis(1));
                    }
                    panic!("it never went down");
                })
                .unwrap();
            let r = it.run_line(&m, "PROBE METHOD=tap", 1);
            watch.join().unwrap();
            r.map_err(|e| e.to_string())
        });
        let e = r.unwrap_err();
        println!("{stuck}: {e}");
        assert_eq!(e.contains("may be on the bed"), stuck, "{e}");
        assert_eq!(m.homed(), [!stuck; 3]);
        if !stuck {
            assert!(x(&mut it).abs() < 0.02);
            continue;
        }
        for (a, b) in (0..8).map_while(|d| sim.jitter(d)) {
            a.set(Duration::ZERO);
            b.set(Duration::ZERO);
        }
        clock.sleep(Duration::from_secs(5));
        // Not through the interpreter, which would drop the offsets itself.
        m.home(&[]).unwrap();
        let there = m.position().toolhead[0].unwrap();
        assert!(there > 1.0, "{there}");
        assert!((x(&mut it) - there).abs() < 0.02, "{there}");
    }
}
