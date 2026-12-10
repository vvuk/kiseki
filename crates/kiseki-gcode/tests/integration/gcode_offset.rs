// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The live G-code offset (`docs/gcode-offset-proposal.md` section 8) on
//! the simulated Ender 3 in virtual time: the target rule (a change rides
//! on the next move naming any of X/Y/Z), G90/G91, G92, M114, homing and
//! force-move, MOVE=1, limits, the bed mesh looked up at the shifted XY,
//! jobs (survives job end and start, summary line, console lines while
//! printing and paused).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_gcode::job::{InjectError, Job, JobOptions, JobState};
use kiseki_gcode::{GcodeOffset, Interpreter};
use kiseki_machine::sim::{BedSurface, SimOptions, SimPrinter};
use kiseki_machine::{Machine, MachineOptions};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn config() -> PrinterConfig {
    kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"),
            &LoadOptions {
                board_dirs: vec![root().join("configs/boards")],
                include_dirs: Vec::new(),
            },
        )
        .unwrap(),
    )
}

fn up_with(cfg: &PrinterConfig, surface: Option<BedSurface>) -> (Machine, SimPrinter) {
    let mut so = SimOptions {
        clock: Some(kiseki_time::World::new(3)),
        start: Some([30.0, 30.0, 12.0]),
        ..SimOptions::default()
    };
    if let Some(s) = surface {
        so.bed_surface = s;
        so.bed_tilt = [0.0, 0.002, -0.001];
    }
    let (sim, links) = SimPrinter::spawn(cfg, &so).unwrap();
    let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    (m, sim)
}

fn up() -> (Machine, SimPrinter) {
    up_with(&config(), None)
}

fn down(m: Machine, sim: SimPrinter) {
    let _ = m.shutdown();
    drop(m);
    sim.stop();
}

fn run(it: &mut Interpreter, m: &Machine, lines: &str) -> Vec<String> {
    let mut out = Vec::new();
    for l in lines.lines() {
        if let Some(s) = it.run_line(m, l, 1).unwrap_or_else(|e| panic!("{l}: {e}")) {
            out.push(s);
        }
    }
    m.wait_idle().unwrap();
    out
}

fn z(m: &Machine) -> f64 {
    m.queued_pose().unwrap()[2]
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

/// A Z adjust rides on the next move naming X only (user decision
/// 2026-12-03), in G90 and G91 alike; M114 (logical) is unchanged by it.
#[test]
fn adjust_applies_to_next_move_g90_and_g91() {
    let (m, sim) = up();
    let mut it = Interpreter::default();
    run(&mut it, &m, "G28\nG1 X50 Y50 Z5 F6000");
    assert!(near(z(&m), 5.0));
    let o = run(&mut it, &m, "SET_GCODE_OFFSET Z_ADJUST=-0.1");
    assert_eq!(o, ["gcode offset X:0.0000 Y:0.0000 Z:-0.1000"]);
    // Nothing moves until the next move.
    assert!(near(z(&m), 5.0));
    // An E-only move does not carry it.
    run(&mut it, &m, "M83\nG1 E0 F300");
    assert!(near(z(&m), 5.0));
    run(&mut it, &m, "G1 X60");
    assert!(near(z(&m), 4.9), "{}", z(&m));
    let p = run(&mut it, &m, "M114");
    assert!(p[0].contains("Z:5.0000"), "{p:?}");
    assert!(p[0].contains("gcode offset X:0.0000 Y:0.0000 Z:-0.1000"));
    // G91: the change applies once.
    run(
        &mut it,
        &m,
        "SET_GCODE_OFFSET Z_ADJUST=0.3\nG91\nG1 Z1\nG1 X1\nG90",
    );
    assert!(near(z(&m), 6.2), "{}", z(&m));
    let p = run(&mut it, &m, "M114");
    assert!(p[0].starts_with("X:61.0000 Y:50.0000 Z:6.0000"), "{p:?}");
    // X/Y too.
    run(&mut it, &m, "SET_GCODE_OFFSET X=0.4 Y=-0.25\nG1 Z6");
    let q = m.queued_pose().unwrap();
    assert!(near(q[0], 61.4) && near(q[1], 49.75), "{q:?}");
    assert_eq!(
        run(&mut it, &m, "GET_GCODE_OFFSET"),
        ["gcode offset X:0.4000 Y:-0.2500 Z:0.2000"]
    );
    down(m, sim);
}

/// G28, G92 and FORCE_MOVE keep the offset; the next move carries all
/// of it; homing itself ignores it.
#[test]
fn survives_g28_g92_forcemove_and_homing_ignores_it() {
    let (m, sim) = up();
    let mut it = Interpreter::default();
    run(&mut it, &m, "G28");
    let home = m.queued_pose().unwrap();
    run(&mut it, &m, "SET_GCODE_OFFSET Z=0.3\nG1 Z5\nG28");
    let again = m.queued_pose().unwrap();
    for i in 0..3 {
        assert!(
            (again[i] - home[i]).abs() < 0.05,
            "homing ignores the offset: {again:?} {home:?}"
        );
    }
    run(&mut it, &m, "G1 X20 Y20 Z5");
    assert!(near(z(&m), 5.3));
    run(&mut it, &m, "G92 Z10");
    assert!(run(&mut it, &m, "M114")[0].contains("Z:10.0000"));
    run(&mut it, &m, "G1 Z11");
    assert!(near(z(&m), 6.3));
    run(&mut it, &m, "FORCE_MOVE Z=1\nG28 Z\nG1 Z5");
    assert!(near(z(&m), 5.3));
    assert_eq!(it.gcode_offset.get(), [0.0, 0.0, 0.3]);
    down(m, sim);
}

/// MOVE=1 when idle queues exactly the change; the logical position is
/// unchanged.
#[test]
fn move_1_idle_queues_the_delta() {
    let (m, sim) = up();
    let mut it = Interpreter::default();
    run(&mut it, &m, "G28\nG1 X40 Y40 Z2");
    let before = m.queued_pose().unwrap();
    run(
        &mut it,
        &m,
        "SET_GCODE_OFFSET Z_ADJUST=0.25 X_ADJUST=-0.1 MOVE=1",
    );
    let after = m.queued_pose().unwrap();
    assert!(near(after[2] - before[2], 0.25) && near(after[0] - before[0], -0.1));
    assert!(near(after[1], before[1]));
    assert!(run(&mut it, &m, "M114")[0].starts_with("X:40.0000 Y:40.0000 Z:2.0000"));
    // The next move does not apply it again.
    run(&mut it, &m, "G1 X41");
    assert!(near(z(&m), after[2]));
    down(m, sim);
}

/// The per-command limit: 0.5 mm without the node, a set measured by its
/// difference, mixed set/adjust refused, nothing changed on a refusal;
/// the config's `max-change` applies; axis travel still checked.
#[test]
fn limits() {
    let (m, sim) = up();
    let mut it = Interpreter::default();
    run(&mut it, &m, "G28");
    for bad in [
        "SET_GCODE_OFFSET Z_ADJUST=0.6",
        "SET_GCODE_OFFSET Z=-0.51",
        "SET_GCODE_OFFSET Z=0.1 Z_ADJUST=0.1",
        "SET_GCODE_OFFSET X_ADJUST=0.1 Z_ADJUST=1",
    ] {
        assert!(it.run_line(&m, bad, 1).is_err(), "{bad}");
    }
    assert_eq!(it.gcode_offset.get(), [0.0; 3]);
    run(
        &mut it,
        &m,
        "SET_GCODE_OFFSET Z=0.5\nSET_GCODE_OFFSET Z=0.9",
    );
    assert!(it.run_line(&m, "SET_GCODE_OFFSET Z=0.3", 1).is_err());
    down(m, sim);

    let mut cfg = config();
    cfg.gcode_offset.max_change = 300.0;
    let (m, sim) = up_with(&cfg, None);
    let mut it = Interpreter::default();
    run(&mut it, &m, "G28\nSET_GCODE_OFFSET X=250");
    // The machine-frame target leaves X travel: refused as any move.
    let e = it.run_line(&m, "G1 X10", 1).unwrap_err().to_string();
    assert!(e.to_lowercase().contains("x"), "{e}");
    down(m, sim);
}

/// The mesh is looked up at the shifted XY and fade never scales the
/// offset: an X offset gives the same physical Z as moving there.
#[test]
fn mesh_lookup_at_shifted_xy() {
    let surface = BedSurface {
        centre: (117.5, 117.5),
        radius: 117.5,
        bowl: 0.2,
        twist: 0.1,
        bumps: 0.03,
        bump_count: 5,
        bump_width: 117.5 / 4.0,
        bump_seed: 3,
    };
    let cfg = config();
    let probe = |prog: &str| {
        let (m, sim) = up_with(&cfg, Some(surface));
        let mut it = Interpreter::default();
        run(&mut it, &m, "G28\nG29");
        run(&mut it, &m, prog);
        let t = sim.toolhead();
        down(m, sim);
        t
    };
    let plain = probe("G1 X70 Y60 Z0.5");
    let at = probe("G1 X90 Y60 Z0.5");
    let shifted = probe("SET_GCODE_OFFSET X=0.5\nSET_GCODE_OFFSET X_ADJUST=0.5\nG1 X89 Y60 Z0.5");
    assert!(
        (plain[2] - at[2]).abs() > 1e-3,
        "the mesh varies: {plain:?} {at:?}"
    );
    assert!((shifted[0] - at[0]).abs() < 0.01, "{shifted:?} {at:?}");
    assert!((shifted[2] - at[2]).abs() < 0.005, "{shifted:?} {at:?}");
    // Z at 3 mm is inside the fade band: the offset is added unfaded.
    let a = probe("G1 X90 Y60 Z3");
    let b = probe("SET_GCODE_OFFSET Z=-0.4\nG1 X90 Y60 Z3.4");
    assert!((a[2] - b[2]).abs() < 0.005, "{a:?} {b:?}");
}

const JOB: &str = "G28\nG1 X50 Y50 Z3 F6000\nG1 X60\nG4 P2000\nG1 X70\nG1 X80\n";

fn job(text: &str, cell: &GcodeOffset, applied: [f64; 3]) -> Job {
    Job::from_text(
        "t.gcode",
        text.to_string(),
        JobOptions {
            status_interval: Duration::from_millis(100),
            gcode_offset: cell.clone(),
            offset_applied: applied,
            ..JobOptions::default()
        },
    )
}

/// An offset set in one job applies in the next; the summary names it;
/// console lines while printing set it, MOVE=1 is refused; a change made
/// while paused applies to the move after resume.
#[test]
fn jobs_console_and_pause() {
    let (m, sim) = up();
    let cell = GcodeOffset::default();
    let r = job(
        "G28\nSET_GCODE_OFFSET Z_ADJUST=0.2\nG1 X10 Y10 Z1\n",
        &cell,
        [0.0; 3],
    )
    .run(&m, |_| {});
    assert_eq!(r.status.state, JobState::Done);
    assert!(near(z(&m), 1.2));
    assert_eq!(
        r.output.last().unwrap(),
        "gcode offset X:0.0000 Y:0.0000 Z:0.2000"
    );
    assert!(!r.interpreter.in_job);
    // A second job: G1 Z is relative to the applied offset left behind.
    let r = job("G91\nG1 Z1\n", &cell, r.interpreter.offset_applied).run(&m, |_| {});
    assert_eq!(r.status.state, JobState::Done);
    assert!(near(z(&m), 2.2), "{}", z(&m));

    // Console lines during the job.
    type Answers = Arc<Mutex<Vec<(String, Result<Vec<String>, InjectError>)>>>;
    let answers: Answers = Arc::default();
    let j = job(JOB, &cell, r.interpreter.offset_applied);
    let h = j.handle();
    let give = |line: &str| {
        let (a, l) = (answers.clone(), line.to_string());
        h.inject(line, Box::new(move |r| a.lock().unwrap().push((l, r))));
    };
    give("SET_GCODE_OFFSET Z_ADJUST=-0.05");
    give("SET_GCODE_OFFSET Z_ADJUST=0.01 MOVE=1");
    give("GET_GCODE_OFFSET");
    let mut paused = false;
    let mut resumed = false;
    let r = j.run(&m, |st| {
        if st.state == JobState::Running && !paused {
            paused = true;
            h.pause();
        }
        if st.state == JobState::Paused && !resumed {
            resumed = true;
            give("SET_GCODE_OFFSET Z_ADJUST=0.1");
            h.resume();
        }
    });
    assert_eq!(r.status.state, JobState::Done, "{:?}", r.status.state);
    let a = answers.lock().unwrap();
    assert!(a[0].1.is_ok(), "{:?}", a[0]);
    assert!(
        matches!(&a[1].1, Err(InjectError::Failed(e)) if e.contains("MOVE=1")),
        "{:?}",
        a[1]
    );
    assert_eq!(
        a[2].1.as_ref().unwrap(),
        &["gcode offset X:0.0000 Y:0.0000 Z:0.1500"]
    );
    assert!(paused && a.len() >= 4, "{a:?}");
    // 0.2 - 0.05 + 0.1, applied by the moves after resume.
    assert!(near(cell.get()[2], 0.25));
    assert!(near(z(&m), 3.25), "{}", z(&m));
    down(m, sim);
}

/// A partial G28 resets the applied offset of the homed axes only: the
/// others keep what the machine position already carries (review finding
/// 1: `G28 X` used to make the next move add Z again, walking Z down).
#[test]
fn partial_home_resets_only_the_homed_axes() {
    let (m, sim) = up();
    let mut it = Interpreter::default();
    run(
        &mut it,
        &m,
        "G28\nSET_GCODE_OFFSET Z=-0.2\nG1 X50 Y50 Z5 F6000",
    );
    assert!(near(z(&m), 4.8), "{}", z(&m));
    for _ in 0..3 {
        run(&mut it, &m, "G28 X\nG1 X50");
        assert!((z(&m) - 4.8).abs() < 0.01, "Z walked: {}", z(&m));
    }
    // G28 Y, then a G91 move on Z must not reapply an X offset.
    run(&mut it, &m, "SET_GCODE_OFFSET X=0.3\nG1 X50");
    let x = m.queued_pose().unwrap()[0];
    assert!((x - 50.3).abs() < 0.01, "{x}");
    run(&mut it, &m, "G28 Y\nG91\nG1 Z1\nG90");
    let q = m.queued_pose().unwrap();
    assert!((q[0] - 50.3).abs() < 0.01, "X reapplied: {q:?}");
    assert!((q[2] - 5.8).abs() < 0.01, "{q:?}");
    down(m, sim);
}

/// MOVE=1 with an axis not homed refuses the whole command and leaves
/// the offset as it was, so a retry cannot apply the change twice.
#[test]
fn move_1_unhomed_is_atomic() {
    let (m, sim) = up();
    let mut it = Interpreter::default();
    let err = it
        .run_line(&m, "SET_GCODE_OFFSET Z_ADJUST=0.2 MOVE=1", 1)
        .unwrap_err();
    assert!(err.to_string().to_lowercase().contains("home"), "{err}");
    assert_eq!(it.gcode_offset.get(), [0.0; 3]);
    // A retry gives the same refusal, not a doubled change.
    assert!(
        it.run_line(&m, "SET_GCODE_OFFSET Z_ADJUST=0.2 MOVE=1", 1)
            .is_err()
    );
    assert_eq!(it.gcode_offset.get(), [0.0; 3]);
    // Homed: it works.
    run(&mut it, &m, "G28\nSET_GCODE_OFFSET Z_ADJUST=0.2 MOVE=1");
    assert_eq!(it.gcode_offset.get(), [0.0, 0.0, 0.2]);
    down(m, sim);
}

/// Z tilt keeps `u` and neither it nor `probe_point` sees it: the probe
/// results agree (to four Z microsteps) with and without an offset, and the
/// toolhead after the next move differs by exactly `u`.
#[test]
fn ztilt_and_probe_point_ignore_the_offset() {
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
    let mut res = Vec::new();
    for pre in ["", "SET_GCODE_OFFSET Z=0.4 X=0.3\nG1 X100 Y100 Z10 F6000\n"] {
        let so = SimOptions {
            clock: Some(kiseki_time::World::new(3)),
            start: Some([150.0, 150.0, 30.0]),
            bed_tilt: [0.0, 0.002, -0.001],
            ..SimOptions::default()
        };
        let (sim, links) = SimPrinter::spawn(&cfg, &so).unwrap();
        let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
        m.enable().unwrap();
        let mut it = Interpreter::default();
        let out = run(&mut it, &m, &format!("G28\n{pre}Z_TILT_ADJUST"));
        let p = m.probe_point(150.0, 150.0).unwrap();
        run(&mut it, &m, "G1 X150 Y150 Z5 F6000");
        let t = sim.toolhead();
        res.push((out.last().cloned(), (p.nozzle, p.probe, p.z), t));
        down(m, sim);
    }
    // The corrections and the probed heights agree to the probe's step
    // quantization (the runs start from different positions, so their
    // trigger samples fall at different instants; an offset seen by Z tilt
    // would show as 0.4 mm): within four Z microsteps (0.00125 mm on the
    // Trident). Observed: about 0.0004 mm, and 0.0007 mm once the clock
    // samples were dithered (ksk-23tv: every instant after bring-up moved;
    // the clock models' part of it is under 10 µs x 5 mm/s = 0.05 µm).
    let z = cfg
        .steppers
        .iter()
        .find(|s| crate::role_moves(s.role, kiseki_config::Axis::Z))
        .unwrap();
    let tol = 4.0 * z.rotation_distance / f64::from(z.full_steps) / f64::from(z.microsteps);
    assert!(tol < 0.002, "four Z microsteps: {tol} mm");
    let lines = |r: &Option<String>| -> Vec<String> {
        r.as_deref().unwrap().lines().map(str::to_string).collect()
    };
    let (a, b) = (lines(&res[0].0), lines(&res[1].0));
    assert_eq!(a.len(), b.len(), "Z tilt result: {a:?} {b:?}");
    for (la, lb) in a.iter().zip(&b) {
        let nums = |l: &str| -> Vec<f64> {
            l.split(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-' || c == '+'))
                .filter_map(|w| w.trim_start_matches('+').parse().ok())
                .collect()
        };
        let (na, nb) = (nums(la), nums(lb));
        assert_eq!(na.len(), nb.len(), "{la} / {lb}");
        for (x, y) in na.iter().zip(&nb) {
            assert!((x - y).abs() <= tol, "Z tilt result: {la} / {lb}");
        }
    }
    let (pa, pb) = (res[0].1, res[1].1);
    assert_eq!((pa.0, pa.1), (pb.0, pb.1), "probe_point");
    assert!((pa.2 - pb.2).abs() <= tol, "probe_point z: {pa:?} {pb:?}");
    assert!((res[1].2[0] - res[0].2[0] - 0.3).abs() < 0.01, "{res:?}");
    assert!((res[1].2[2] - res[0].2[2] - 0.4).abs() < 0.01, "{res:?}");
}
