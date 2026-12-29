// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Bed mesh through G-code on the simulator, in virtual time: the full
//! sequences (Trident with the switch probe and the simulated eddy
//! Trident: G28, Z_TILT_ADJUST, BED_MESH_CALIBRATE, a short heated print;
//! Ender 3: G28, G29, the same print) and the commands' parsing.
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
                .join(
                    if name.starts_with("corexy")
                        || name.starts_with("sovol")
                        || name == "trident-eddy.kdl"
                    {
                        "configs/sim"
                    } else {
                        "configs/printers"
                    },
                )
                .join(name),
            &LoadOptions {
                board_dirs: Vec::new(),
                ..Default::default()
            },
        )
        .unwrap(),
    )
}

/// `BED_MESH_CALIBRATE` without a `METHOD=`.
fn measure(area: MeshRequest) -> Command {
    Command::BedMeshCalibrate { area, method: None }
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
    let prog = std::fs::read_to_string(root().join("data/test-data/small-print.gcode"))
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
    let cfg = load("trident-manta-ebb36.kdl");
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

/// The same on the simulated eddy Trident (`configs/sim/trident-eddy.kdl`:
/// Z homes on the eddy probe, Z tilt and the mesh read it at the lift).
#[test]
fn trident_eddy_home_z_tilt_mesh_and_a_heated_print() {
    let cfg = load("trident-eddy.kdl");
    let r = print_with(
        &cfg,
        [150.0, 150.0, 30.0],
        bed(150.0, 150.0),
        "Z_TILT_ADJUST\nBED_MESH_CALIBRATE",
    );
    assert!(r.stats.error.is_none(), "{:?}", r.stats.error);
    let out = r.output.join("\n");
    assert!(
        out.contains("z-tilt: probe pass 0 (eddy probe): X10.0 Y60.0 z="),
        "{out}"
    );
    assert!(out.contains("z-tilt: round 1 corrections:"), "{out}");
    assert!(
        out.contains("z-tilt: done") && out.contains("Z homed again"),
        "{out}"
    );
    assert!(out.contains("bed-mesh: point 25/25"), "{out}");
    assert!(out.contains("bed-mesh: applied"), "{out}");
    assert!(!r.state.contains("fault"), "{}", r.state);
}

/// Z_TILT_ADJUST on the switch Trident with a bed needing 2.6 mm at the
/// rear screw (more than max-correction 2, within the caps): the console
/// shows the coarse step, its check, the hand-over and the summary
///.
#[test]
fn trident_z_tilt_coarse_step_on_the_console() {
    let cfg = load("trident-manta-ebb36.kdl");
    let so = SimOptions {
        seed: 5,
        start: Some([150.0, 150.0, 30.0]),
        // The bed rising toward the rear: 2.6 mm at the rear screw
        // (251.16 mm behind the pivots' centre).
        bed_tilt: [0.0, 0.0, -2.6 / 251.16],
        ..SimOptions::default()
    };
    let r = kiseki_gcode::sim::run(&cfg, &so, b"G28\nZ_TILT_ADJUST\nM114\n".as_slice()).unwrap();
    let out = r.output.join("\n");
    println!("{out}");
    assert!(r.stats.error.is_none(), "{:?}", r.stats.error);
    assert!(
        out.contains(
            "z-tilt: coarse step 1 (77 % of the need, more than max-correction): z-front-left"
        ),
        "{out}"
    );
    assert!(
        out.contains("z-tilt: probe pass after coarse step 1 (switch probe)"),
        "{out}"
    );
    assert!(
        out.contains("z-tilt: coarse step 1 check: the bed moved as the pivots predict within"),
        "{out}"
    );
    assert!(
        out.contains("z-tilt: within max-correction after 1 coarse step(s); Z homed again"),
        "{out}"
    );
    assert!(
        out.contains("z-tilt: done after 1 coarse step(s) and 1 round(s)"),
        "{out}"
    );
    assert!(!r.state.contains("fault"), "{}", r.state);
}

/// `QUAD_GANTRY_LEVEL` in a file: its parameters, its lines, and an error
/// that ends the file.
#[test]
fn sv08_quad_gantry_level_on_the_console() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let cfg = PrinterConfig::load(
        root.join("configs/sim/sovol-sv08-burst-groups.kdl"),
        &LoadOptions::default(),
    )
    .unwrap();
    let so = SimOptions {
        start: Some([175.0, 175.0, 12.0]),
        gantry_corners: [0.4, -0.5, 0.4, -0.3],
        ..SimOptions::default()
    };
    let file =
        b"G28\nquad_gantry_level max_correction=0.3 RETRIES=3\nG1 X100 Y100 Z1 F6000\nM400\n";
    let r = kiseki_gcode::sim::run(&cfg, &so, file.as_slice()).unwrap();
    let out = r.output.join("\n");
    println!("{out}");
    assert!(r.stats.error.is_none(), "{:?}", r.stats.error);
    for want in [
        "quad-gantry-level: probe pass 0 (switch probe): X15.0 Y15.0 z=",
        "quad-gantry-level: correction 1 (60 % of the need, more than max-correction): front-left (z1) -0.2",
        "quad-gantry-level: correction 2: front-left (z1) -0.1",
        "quad-gantry-level: done after 2 correction(s), spread 0.0",
    ] {
        assert!(out.contains(want), "{want}: {out}");
    }
    let file = b"G28\nQUAD_GANTRY_LEVEL RETRIES=1 MAX_CORRECTION=0.1\nM400\nM114\n";
    let r = kiseki_gcode::sim::run(&cfg, &so, file.as_slice()).unwrap();
    let e = format!("{:?}", r.stats.error.expect("the file ends"));
    assert!(e.contains("too far out of level"), "{e}");
}

/// One motor by itself, as typed.
#[test]
fn one_motor_by_itself() {
    let cfg = load("sovol-sv08-burst-groups.kdl");
    let so = kiseki_machine::sim::SimOptions {
        clock: Some(kiseki_time::World::new(1)),
        motor_groups: true,
        start: Some([175.0, 150.0, 8.0]),
        ..Default::default()
    };
    let file =
        b"M17\nFORCE_MOVE STEPPER=z2 DISTANCE=1\nFORCE_MOVE STEPPER=z2 DISTANCE=-1 SPEED=4\nSTEPPER_BUZZ STEPPER=z2\nM84\nSTEPPER_BUZZ STEPPER=z3\n";
    let r = kiseki_gcode::sim::run(&cfg, &so, file.as_slice()).unwrap();
    let out = r.output.join("\n");
    println!("{out}");
    assert!(r.stats.error.is_none(), "{:?}", r.stats.error);
    for want in [
        "force-move: `z2` alone +1.000 mm; Z is unhomed",
        "force-move: `z2` alone -1.000 mm; Z is unhomed",
        "stepper-buzz: `z2` alone moved +1 mm and back, 5 times\n",
        "stepper-buzz: `z3` alone moved +1 mm and back, 5 times; the motors were off: they were turned on and stay on",
    ] {
        assert!(out.contains(want), "{want}: {out}");
    }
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
    assert_eq!(parse_line("G29").unwrap(), Some(measure(MeshRequest::Full)));
    assert_eq!(
        parse_line("bed_mesh_calibrate ; go").unwrap(),
        Some(measure(MeshRequest::Full))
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

// ------------------------------------------------- region of a run (ksk-213c)

use kiseki_config::Axis;
use kiseki_gcode::MeshRequest;
use kiseki_gcode::extents::PrintArea;
use kiseki_gcode::job::{Job, JobOptions, JobState};
use kiseki_machine::sim::SimPrinter;
use kiseki_machine::{Machine, MachineOptions};

/// The Trident (switch probe at the nozzle, mesh 10..290 x 40..240 with
/// 5 x 5 points: spacing 70 x 50, Z homed at X150 Y100), cold extrusion
/// allowed (no heating in these jobs), up and enabled.
fn trident_up(seed: u64) -> (PrinterConfig, SimOptions, Machine, SimPrinter) {
    let mut cfg = load("trident-manta-ebb36.kdl");
    cfg.extruder_mut().unwrap().allow_cold = true;
    let so = SimOptions {
        clock: Some(kiseki_time::World::new(seed)),
        start: Some([150.0, 150.0, 30.0]),
        bed_tilt: [0.0, 0.0004, -0.0003],
        bed_surface: bed(150.0, 150.0),
        ..SimOptions::default()
    };
    let (sim, links) = SimPrinter::spawn(&cfg, &so).unwrap();
    let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    (cfg, so, m, sim)
}

fn down(m: Machine, sim: SimPrinter) {
    let _ = m.shutdown();
    drop(m);
    sim.stop();
}

fn job(text: &str) -> Job {
    Job::from_text("adaptive.gcode", text.to_string(), JobOptions::default())
}

/// The bed points of the `bed-mesh: point` lines.
fn probed(out: &[String]) -> Vec<(f64, f64)> {
    out.iter()
        .flat_map(|l| l.lines())
        .filter_map(|l| {
            let rest = l.strip_prefix("bed-mesh: point ")?;
            let mut w = rest.split_whitespace().skip(1);
            let x = w.next()?.strip_prefix('X')?.parse().ok()?;
            let y = w
                .next()?
                .strip_prefix('Y')?
                .trim_end_matches(':')
                .parse()
                .ok()?;
            Some((x, y))
        })
        .collect()
}

/// Spread of grid value + injected gap over the grid (0 for a mesh that
/// is exactly the negated bed shape).
fn shape_error(mesh: &kiseki_machine::BedMesh, o: &SimOptions) -> f64 {
    let gap = |x: f64, y: f64| {
        o.bed_tilt[0] + o.bed_tilt[1] * x + o.bed_tilt[2] * y + o.bed_surface.gap(x, y)
    };
    let v: Vec<f64> = (0..mesh.count.1)
        .flat_map(|j| (0..mesh.count.0).map(move |i| (i, j)))
        .map(|(i, j)| {
            let (x, y) = mesh.point(i, j);
            mesh.z[j * mesh.count.0 + i] + gap(x, y)
        })
        .collect();
    let hi = v.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let lo = v.iter().copied().fold(f64::INFINITY, f64::min);
    hi - lo
}

/// A print whose lines span X200..240 Y140..175 and whose arc reaches up
/// to Y195: its extents are bounded by the arc, not by its end points.
const PRINT: &str = "G90\nM83\nG1 Z0.3 F600\nG0 X200 Y140 F6000\n\
    G1 X240 Y140 E1.5 F1800\nG1 X240 Y175 E1.2\nG3 X200 Y175 I-20 J0 E2\n\
    G1 X200 Y140 E1.2\nG1 E-0.8\nG0 Z5\nG0 X20 Y20 ; travel away: not print\n";

#[test]
fn adaptive_mesh_in_a_job_probes_only_the_print_area() {
    let (cfg, o, m, sim) = trident_up(11);
    let text = format!("G28\nBED_MESH_CALIBRATE ADAPTIVE=1\n{PRINT}");
    let j = job(&text);
    let PrintArea::Area(a) = j.print_area() else {
        panic!("{:?}", j.print_area());
    };
    assert!(
        (a.0.0 - 200.0).abs() < 1e-9 && (a.1.0 - 240.0).abs() < 1e-9,
        "{a:?}"
    );
    assert!(
        (a.0.1 - 140.0).abs() < 1e-9 && (a.1.1 - 195.0).abs() <= 0.011,
        "{a:?}"
    );
    let r = j.run(&m, |_| {});
    for l in &r.output {
        println!("{l}");
    }
    assert_eq!(r.status.state, JobState::Done, "{:?}", r.status.state);
    let out = r.output.join("\n");
    assert!(
        out.contains(
            "bed-mesh: print area X196.0..244.0 Y134.5..200.5 (the file's extruding moves, margin 10 %)"
        ),
        "{out}"
    );
    // 40 x 55 mm (the arc) grown by 10 % of its size on each side. X:
    // 48 mm, one cell of 70 centred on 220; Y: 66 mm, two cells of 50
    // centred on 167.5.
    let (mesh, active) = m.bed_mesh().unwrap();
    assert!(active);
    assert_eq!(mesh.count, (2, 3));
    assert!(
        (mesh.min.0 - 185.0).abs() < 1e-9 && (mesh.max.0 - 255.0).abs() < 1e-9,
        "{mesh:?}"
    );
    assert!(
        (mesh.min.1 - 117.5).abs() < 0.01 && (mesh.max.1 - 217.5).abs() < 0.01,
        "{mesh:?}"
    );
    // Six points, all on that grid, then the zero at the homing point.
    let pts = probed(&r.output);
    assert_eq!(pts.len(), 6, "{pts:?}");
    for (k, (i, j)) in [(0, 0), (1, 0), (1, 1), (0, 1), (0, 2), (1, 2)]
        .iter()
        .enumerate()
    {
        let (x, y) = mesh.point(*i, *j);
        assert!(
            (pts[k].0 - x).abs() <= 0.05 && (pts[k].1 - y).abs() <= 0.05,
            "{pts:?}"
        );
    }
    assert!(
        out.contains("bed-mesh: zero reading at the homing point X150.0 Y100.0"),
        "{out}"
    );
    // The injected bed, reproduced as in the whole-region tests (no probe
    // noise here: within two Z microsteps).
    let us = 1.0
        / cfg
            .steppers
            .iter()
            .find(|s| crate::role_moves(s.drives, Axis::Z))
            .unwrap()
            .steps_per_mm();
    let err = shape_error(&mesh, &o);
    assert!(err <= 2.0 * us, "{err}");
    // Outside the measured grid the clamped edge values apply.
    assert_eq!(mesh.at(20.0, 20.0), mesh.at(185.0, 117.5));
    down(m, sim);
}

#[test]
fn adaptive_falls_back_to_the_whole_region() {
    let (_cfg, _o, m, sim) = trident_up(12);
    // A job without extruding moves.
    let r = job("G28\nBED_MESH_CALIBRATE ADAPTIVE=1\nG0 X50 Y50 F6000\nG1 E-1\n").run(&m, |_| {});
    assert_eq!(r.status.state, JobState::Done, "{:?}", r.status.state);
    let out = r.output.join("\n");
    assert!(
        out.contains("ADAPTIVE=1: the job's file has no extruding move; measuring the whole configured region"),
        "{out}"
    );
    assert!(out.contains("bed-mesh: point 25/25"), "{out}");
    assert_eq!(m.bed_mesh().unwrap().0.count, (5, 5));
    // A job over a stream: not read ahead.
    let r = Job::from_reader(
        "stream",
        Box::new(std::io::Cursor::new(format!(
            "BED_MESH_CALIBRATE ADAPTIVE=1\n{PRINT}"
        ))),
        None,
        None,
        JobOptions::default(),
    )
    .run(&m, |_| {});
    assert_eq!(r.status.state, JobState::Done, "{:?}", r.status.state);
    let out = r.output.join("\n");
    assert!(out.contains("print area is unknown"), "{out}");
    assert!(out.contains("bed-mesh: point 25/25"), "{out}");
    down(m, sim);
}

/// The note about moves outside the configured region (X10..290) is about
/// the print, not about the margin around it.
#[test]
fn only_a_print_outside_the_region_is_noted_not_its_margin() {
    let (_cfg, _o, m, sim) = trident_up(14);
    for (x0, x1, grown, noted) in [
        (20, 280, "X-6.0..306.0", false),
        (5, 105, "X-5.0..115.0", true),
    ] {
        let r = job(&format!(
            "G28\nBED_MESH_CALIBRATE ADAPTIVE=1\nM83\nG0 X{x0} Y100 Z0.3 F6000\nG1 X{x1} Y110 E5 F6000\n"
        ))
        .run(&m, |_| {});
        assert_eq!(r.status.state, JobState::Done, "{:?}", r.status.state);
        let out = r.output.join("\n");
        assert!(out.contains(&format!("print area {grown}")), "{out}");
        assert_eq!(
            out.contains("outside the configured region"),
            noted,
            "{out}"
        );
    }
    down(m, sim);
}

#[test]
fn adaptive_on_the_console_measures_the_whole_region() {
    let cfg = load("trident-manta-ebb36.kdl");
    let so = SimOptions {
        seed: 3,
        start: Some([150.0, 150.0, 30.0]),
        ..SimOptions::default()
    };
    let r = kiseki_gcode::sim::run(&cfg, &so, "G28\nBED_MESH_CALIBRATE ADAPTIVE=1\n".as_bytes())
        .unwrap();
    assert!(r.stats.error.is_none(), "{:?}", r.stats.error);
    let out = r.output.join("\n");
    assert!(out.contains("ADAPTIVE=1: outside a print job"), "{out}");
    assert!(out.contains("bed-mesh: point 25/25"), "{out}");
}

#[test]
fn explicit_region_from_the_console_and_partly_outside() {
    let cfg = load("trident-manta-ebb36.kdl");
    let so = SimOptions {
        seed: 4,
        start: Some([150.0, 150.0, 30.0]),
        ..SimOptions::default()
    };
    // 60 x 40 at spacing 70 x 50: one cell each way, 4 points, and the
    // zero (150, 100) inside it: no extra reading.
    let r = kiseki_gcode::sim::run(
        &cfg,
        &so,
        "G28\nBED_MESH_CALIBRATE MESH_MIN=120,80 MESH_MAX=180,120\n".as_bytes(),
    )
    .unwrap();
    assert!(r.stats.error.is_none(), "{:?}", r.stats.error);
    let out = r.output.join("\n");
    println!("{out}");
    assert_eq!(probed(&r.output).len(), 4, "{out}");
    assert!(
        out.contains("bed-mesh: measuring X115.0..185.0 Y75.0..125.0, 2 x 2 points"),
        "{out}"
    );
    assert!(!out.contains("zero reading"), "{out}");
    // Partly outside the configured region: clipped, said so.
    let r = kiseki_gcode::sim::run(
        &cfg,
        &so,
        "G28\nBED_MESH_CALIBRATE MESH_MIN=250,0 MESH_MAX=320,60\n".as_bytes(),
    )
    .unwrap();
    assert!(r.stats.error.is_none(), "{:?}", r.stats.error);
    let out = r.output.join("\n");
    assert!(
        out.contains("outside the configured region X10..290 Y40..240"),
        "{out}"
    );
    assert!(
        out.contains("bed-mesh: measuring X220.0..290.0 Y40.0..90.0, 2 x 2 points"),
        "{out}"
    );
    assert!(out.contains("zero reading"), "{out}");
}

/// A start macro passes the parameters through.
#[test]
fn a_start_macro_passes_the_region_through() {
    let mut text =
        std::fs::read_to_string(root().join("configs/printers/trident-manta-ebb36.kdl")).unwrap();
    text.push_str(
        "gcode-macro \"START\" {\n    param \"A\" type=\"number\" default=1\n    param \"M\" type=\"number\" default=0\n    gcode #\"\"\"\n        G28\n        BED_MESH_CALIBRATE ADAPTIVE={A} ADAPTIVE_MARGIN={M}\n        \"\"\"#\n}\ngcode-macro \"AREA\" {\n    param \"X\" type=\"number\"\n    gcode #\"\"\"\n        BED_MESH_CALIBRATE MESH_MIN={X},80 MESH_MAX={X + 60},120\n        \"\"\"#\n}\n",
    );
    let dir = std::env::temp_dir().join(format!("kiseki-adaptive-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("trident-manta-ebb36.kdl");
    std::fs::write(&path, text).unwrap();
    let cfg = kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            &path,
            &LoadOptions {
                board_dirs: vec![root().join("configs/boards")],
                ..Default::default()
            },
        )
        .unwrap(),
    );
    let _ = std::fs::remove_dir_all(&dir);
    let mut cfg = cfg;
    cfg.extruder_mut().unwrap().allow_cold = true;
    let so = SimOptions {
        clock: Some(kiseki_time::World::new(13)),
        start: Some([150.0, 150.0, 30.0]),
        ..SimOptions::default()
    };
    let (sim, links) = SimPrinter::spawn(&cfg, &so).unwrap();
    let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    let r = job(&format!("START M=5\n{PRINT}")).run(&m, |_| {});
    assert_eq!(r.status.state, JobState::Done, "{:?}", r.status.state);
    let out = r.output.join("\n");
    assert!(
        out.contains(
            "print area X195.0..245.0 Y135.0..200.0 (the file's extruding moves, margin 5 mm)"
        ),
        "{out}"
    );
    // 50 x 65 mm: one cell by two.
    assert_eq!(m.bed_mesh().unwrap().0.count, (2, 3), "{out}");
    let r = job("AREA X=120\n").run(&m, |_| {});
    assert_eq!(r.status.state, JobState::Done, "{:?}", r.status.state);
    assert_eq!(probed(&r.output).len(), 4);
    down(m, sim);
}

/// A switch probe that cannot reach its homing point: the grid grows
/// toward it, and the "measuring" note names the grid probed (not the one
/// asked for).
#[test]
fn the_measuring_note_names_the_grown_grid() {
    let mut text =
        std::fs::read_to_string(root().join("configs/printers/trident-manta-ebb36.kdl")).unwrap();
    // The probe 25 mm behind the nozzle, the mesh over X/Y 30..270, the
    // homing point off the bed's front edge.
    for (from, to) in [
        ("    probe-offset x=0 y=0\n", "    probe-offset x=0 y=25\n"),
        ("    position-min -0.5\n", "    position-min 0\n"),
        ("        position -0.2\n", "        position 0\n"),
        (
            "        xy-position 150 100\n",
            "        xy-position 150 -50\n",
        ),
        ("    min 10 40\n", "    min 30 30\n"),
        ("    max 290 240\n", "    max 270 270\n"),
    ] {
        assert!(text.contains(from), "{from}");
        text = text.replace(from, to);
    }
    let dir = std::env::temp_dir().join(format!("kiseki-adaptive-grow-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("trident-manta-ebb36.kdl");
    std::fs::write(&path, text).unwrap();
    let cfg = kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            &path,
            &LoadOptions {
                board_dirs: vec![root().join("configs/boards")],
                ..Default::default()
            },
        )
        .unwrap(),
    );
    let _ = std::fs::remove_dir_all(&dir);
    let so = SimOptions {
        seed: 6,
        start: Some([150.0, 150.0, 30.0]),
        ..SimOptions::default()
    };
    let r = kiseki_gcode::sim::run(
        &cfg,
        &so,
        "G28\nBED_MESH_CALIBRATE MESH_MIN=200,200 MESH_MAX=250,250\n".as_bytes(),
    )
    .unwrap();
    assert!(r.stats.error.is_none(), "{:?}", r.stats.error);
    let out = r.output.join("\n");
    println!("{out}");
    // 2 x 2 asked; 3 x 5 probed after growth toward the homing point.
    assert_eq!(probed(&r.output).len(), 15, "{out}");
    assert!(out.contains("bed-mesh: point 15/15"), "{out}");
    assert!(out.contains("3 x 5 points"), "{out}");
    assert!(!out.contains("2 x 2 points"), "{out}");
}

#[test]
fn region_parameters_parse() {
    let p = |l: &str| parse_line(l);
    assert_eq!(
        p("BED_MESH_CALIBRATE MESH_MIN=10,20 MESH_MAX=110.5,120").unwrap(),
        Some(measure(MeshRequest::Area(((10.0, 20.0), (110.5, 120.0)))))
    );
    assert_eq!(
        p("BED_MESH_CALIBRATE ADAPTIVE=1").unwrap(),
        Some(measure(MeshRequest::Adaptive { margin: None }))
    );
    assert_eq!(
        p("BED_MESH_CALIBRATE ADAPTIVE=1 ADAPTIVE_MARGIN=0").unwrap(),
        Some(measure(MeshRequest::Adaptive { margin: Some(0.0) }))
    );
    assert_eq!(
        p("bed_mesh_calibrate adaptive=1 adaptive_margin=7.5").unwrap(),
        Some(measure(MeshRequest::Adaptive { margin: Some(7.5) }))
    );
    assert_eq!(
        p("BED_MESH_CALIBRATE ADAPTIVE=0").unwrap(),
        Some(measure(MeshRequest::Full))
    );
    for bad in [
        "BED_MESH_CALIBRATE MESH_MIN=10,20",
        "BED_MESH_CALIBRATE MESH_MAX=10,20",
        "BED_MESH_CALIBRATE MESH_MIN=10 MESH_MAX=20,30",
        "BED_MESH_CALIBRATE MESH_MIN=50,20 MESH_MAX=20,30",
        "BED_MESH_CALIBRATE MESH_MIN=a,b MESH_MAX=20,30",
        "BED_MESH_CALIBRATE ADAPTIVE=2",
        "BED_MESH_CALIBRATE ADAPTIVE_MARGIN=5",
        "BED_MESH_CALIBRATE ADAPTIVE=1 ADAPTIVE_MARGIN=-1",
        "BED_MESH_CALIBRATE ADAPTIVE=1 ADAPTIVE_MARGIN=500",
        "BED_MESH_CALIBRATE ADAPTIVE=1 MESH_MIN=1,1 MESH_MAX=2,2",
        "BED_MESH_CALIBRATE ADAPTIVE=1 ADAPTIVE=1",
        "BED_MESH_CALIBRATE MESH_MIN=\"1,1\" MESH_MAX=2,2",
        "BED_MESH_CALIBRATE METHOD=rapid",
        "BED_MESH_CALIBRATE METHOD=scan METHOD=scan",
        "G29 ADAPTIVE=1",
        "G29 METHOD=scan",
    ] {
        assert!(p(bad).is_err(), "{bad}");
    }
}

#[test]
fn method_parses_alone_and_with_a_region() {
    use kiseki_machine::MeshMethod::{Scan, Static, Tap};
    for (line, area, method) in [
        ("BED_MESH_CALIBRATE METHOD=scan", MeshRequest::Full, Scan),
        (
            "bed_mesh_calibrate method=STATIC",
            MeshRequest::Full,
            Static,
        ),
        (
            "BED_MESH_CALIBRATE MESH_MIN=1,2 METHOD=scan MESH_MAX=30,40",
            MeshRequest::Area(((1.0, 2.0), (30.0, 40.0))),
            Scan,
        ),
        (
            "BED_MESH_CALIBRATE METHOD=scan ADAPTIVE=1 ADAPTIVE_MARGIN=5",
            MeshRequest::Adaptive { margin: Some(5.0) },
            Scan,
        ),
        (
            "BED_MESH_CALIBRATE ADAPTIVE=1 METHOD=tap",
            MeshRequest::Adaptive { margin: None },
            Tap,
        ),
    ] {
        assert_eq!(
            parse_line(line).unwrap(),
            Some(Command::BedMeshCalibrate {
                area,
                method: Some(method)
            }),
            "{line}"
        );
    }
}

/// `ADAPTIVE=1 METHOD=scan` in a job on the eddy Trident: only the print
/// area's rows, the `point n/N` lines as ever, and the bed's shape.
#[test]
fn adaptive_scan_in_a_job() {
    let mut cfg = load("trident-eddy.kdl");
    cfg.extruder_mut().unwrap().allow_cold = true;
    let so = SimOptions {
        clock: Some(kiseki_time::World::new(12)),
        start: Some([150.0, 150.0, 30.0]),
        bed_tilt: [0.0, 0.0004, -0.0003],
        bed_surface: bed(150.0, 150.0),
        ..SimOptions::default()
    };
    let (sim, links) = SimPrinter::spawn(&cfg, &so).unwrap();
    let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    let r = job(&format!(
        "G28\nBED_MESH_CALIBRATE ADAPTIVE=1 METHOD=scan\n{PRINT}"
    ))
    .run(&m, |_| {});
    let out = r.output.join("\n");
    println!("{out}");
    assert_eq!(r.status.state, JobState::Done, "{:?}", r.status.state);
    let n = probed(&r.output).len();
    assert!(
        n < 25 && out.contains(&format!("bed-mesh: point {n}/{n}")),
        "{out}"
    );
    let (mesh, on) = m.bed_mesh().unwrap();
    assert!(on && mesh.count.0 * mesh.count.1 == n);
    let e = shape_error(&mesh, &so);
    assert!(e <= 0.01, "{e}");
    down(m, sim);
}

/// A mesh of more points than are printed: its points are progress lines
/// only, and the output keeps the statistics.
#[test]
fn a_large_mesh_prints_its_statistics_only() {
    let mut cfg = load("trident-eddy.kdl");
    cfg.bed_mesh.as_mut().unwrap().count = (21, 20);
    let so = SimOptions {
        clock: Some(kiseki_time::World::new(13)),
        start: Some([150.0, 150.0, 30.0]),
        ..SimOptions::default()
    };
    let (sim, links) = SimPrinter::spawn(&cfg, &so).unwrap();
    let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    let r = job("G28\nBED_MESH_CALIBRATE METHOD=scan\n").run(&m, |_| {});
    assert_eq!(r.status.state, JobState::Done, "{:?}", r.status.state);
    let out = r.output.join("\n");
    assert!(probed(&r.output).is_empty(), "{out}");
    assert!(out.contains("bed mesh 21 x 20 over"), "{out}");
    assert!(
        out.contains("bed-mesh: `ks mesh` shows the heights"),
        "{out}"
    );
    assert!(
        out.contains("bed-mesh: applied") && out.len() < 2000,
        "{out}"
    );
    let (mesh, on) = m.bed_mesh().unwrap();
    assert!(on && mesh.count == (21, 20));
    down(m, sim);
}

#[test]
fn probe_parses() {
    use kiseki_machine::{ProbeMethod, ProbeRequest};
    let p = |l: &str| parse_line(l);
    let req = |x, y, method| Some(Command::Probe(ProbeRequest { x, y, method }));
    assert_eq!(p("PROBE").unwrap(), req(None, None, None));
    assert_eq!(
        p("probe x=10 Y=-2.5 method=SCAN").unwrap(),
        req(Some(10.0), Some(-2.5), Some(ProbeMethod::Scan))
    );
    assert_eq!(
        p("PROBE METHOD=tap").unwrap(),
        req(None, None, Some(ProbeMethod::Tap))
    );
    for bad in [
        "PROBE X=a",
        "PROBE X=nan",
        "PROBE X=1 X=2",
        "PROBE Z=1",
        "PROBE METHOD=static",
        "PROBE METHOD=",
        "PROBE METHOD=scan METHOD=scan",
        "PROBE X10",
    ] {
        assert!(p(bad).is_err(), "{bad}");
    }
}
