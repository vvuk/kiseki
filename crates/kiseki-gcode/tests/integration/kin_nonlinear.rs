// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Print jobs on a kinematics with a region it cannot reach (the
//! test-only kinematics, `kiseki_config::kinematics::testing`, a keep-out
//! disc on the bed; `docs/kinematics-trait-proposal.md` "Slice 5", K-593):
//! a G1, an arc, a macro and an exclude-object rejoin that cross it are
//! refused at the move that crosses (nothing of that move is queued; an
//! arc's earlier chords and a macro's earlier moves were, and may have
//! run), and the job takes its refused-move path (as for any refused line:
//! the job fails, the motion queued before the move is brought to rest
//! along its path and the rest dropped, heaters off). The end state is
//! checked: job state, machine
//! Ready and homed, heaters off, motors at rest where the queued view says
//! and where host and device agree.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_config::kinematics::testing::{Region, TestOptions, install};
use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_gcode::job::{Job, JobOptions, JobReport, JobState};
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::{Machine, MachineOptions, State};
use std::path::{Path, PathBuf};
use std::time::Duration;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The Ender 3 fixture (plus `extra` config text) with a keep-out disc of
/// radius 10 at X60 Y150.
fn config(test: &str, extra: &str) -> PrinterConfig {
    let text =
        std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
            .unwrap()
            + extra;
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("gcode-kin-nl-{test}"));
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("printer.kdl");
    std::fs::write(&f, text).unwrap();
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
    install(
        &mut cfg,
        TestOptions {
            reach: Some(Region {
                centre: [60.0, 150.0],
                radius: 10.0,
                keep_out: true,
            }),
            ..Default::default()
        },
    );
    cfg
}

fn up(cfg: &PrinterConfig) -> (Machine, SimPrinter) {
    let (sim, links) = SimPrinter::spawn(
        cfg,
        &SimOptions {
            clock: Some(kiseki_time::World::new(5)),
            start: Some([100.0, 100.0, 10.0]),
            ..SimOptions::default()
        },
    )
    .unwrap();
    let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    (m, sim)
}

fn run(m: &Machine, text: &str) -> JobReport {
    Job::from_text(
        "test.gcode",
        text.to_string(),
        JobOptions {
            status_interval: Duration::from_millis(100),
            ..JobOptions::default()
        },
    )
    .run(m, |_| {})
}

/// The end state after a refused move: the job failed on the refusal, the
/// machine Ready and homed, heaters and fans off, motors at rest where the
/// host and the device agree. Returns the motors.
fn after_refusal(m: &Machine, sim: &SimPrinter, r: &JobReport) -> Vec<i64> {
    println!("{:?}\n{:?}", r.status.state, r.output);
    let JobState::Failed(why) = &r.status.state else {
        panic!("{:?} {:?}", r.status.state, r.output)
    };
    assert!(why.contains("the kinematics cannot reach it"), "{why}");
    assert_eq!(m.state(), State::Ready);
    assert_eq!(m.homed(), [true; 3]);
    assert!(
        m.temperatures().iter().all(|h| h.target == 0.0),
        "{:?}",
        m.temperatures()
    );
    assert!(m.fans().iter().all(|f| f.duty == 0.0));
    let s = sim.motor_steps();
    m.clock().sleep(Duration::from_secs(1));
    assert_eq!(sim.motor_steps(), s, "motors moved");
    let host: Vec<i64> = m.position().motors.iter().map(|x| x.usteps).collect();
    assert_eq!(s, host, "device and host disagree");
    let p = m.position().toolhead;
    let q = m.queued_pose().unwrap();
    for i in 0..3 {
        assert!((p[i].unwrap() - q[i]).abs() < 0.01, "{p:?} {q:?}");
    }
    s
}

const START: &str = "M104 S200\nM140 S60\nG28\nM109 S200\nG90\nM83\nG1 Z0.3 F600\nG1 X40 Y120 F6000\nG1 X40 Y140 E1 F1500\n";

/// A print move across the disc mid-print: refused when its line is
/// queued (the job checks each line as it queues it, not the whole file
/// first), and the job fails with heaters off. The moves accepted before
/// it are not run to their end: the failure stops the queue
/// (`Machine::stop_motion`), which brings committed motion to rest along
/// its path and drops the window not yet committed. Here the refused line
/// follows at once, before the queue committed `G1 X40 Y120` and
/// `G1 X40 Y140`: the toolhead stays where `G1 Z0.3` left it, over Z
/// homing's `xy-position` (X/Y 117.5). With `M400` before the refused
/// line the earlier moves run to their end first: it stops at X40 Y140.
#[test]
fn print_move_refused_mid_print() {
    for (wait, line, xy) in [("", 10, [117.5, 117.5]), ("M400\n", 11, [40.0, 140.0])] {
        let cfg = config("g1", "");
        let (m, sim) = up(&cfg);
        let r = run(
            &m,
            &format!("{START}{wait}G1 X80 Y150 E2\nG1 X100 Y100 E2\n"),
        );
        after_refusal(&m, &sim, &r);
        let JobState::Failed(why) = &r.status.state else {
            unreachable!()
        };
        assert!(why.starts_with(&format!("line {line}: ")), "{why}");
        assert!(why.contains("X40 Y140 -> X80 Y150"), "{why}");
        // The job's own wording: the job stopped, not "machine unchanged".
        assert!(
            why.contains("refused; the job stops (motion already sent is not undone): "),
            "{why}"
        );
        assert!(!why.contains("machine unchanged"), "{why}");
        let p = m.position().toolhead.map(Option::unwrap);
        println!("{wait:?}: stopped at {p:?}");
        assert!(
            (p[0] - xy[0]).abs() < 0.01 && (p[1] - xy[1]).abs() < 0.01,
            "{wait:?}: {p:?}, want X/Y {xy:?}"
        );
        assert!((p[2] - 0.3).abs() < 0.01, "{p:?}");
        let _ = m.shutdown();
        drop(m);
        sim.stop();
    }
}

/// An arc (G2) whose chords cross the disc: refused at the chord that
/// crosses; the chords before it were queued (an arc is a run of moves)
/// and are brought to rest with the rest of the queue.
#[test]
fn arc_across_the_disc() {
    let cfg = config("arc", "");
    let (m, sim) = up(&cfg);
    // From X40 Y140 a half circle through X60 Y160... around centre X60 Y140
    // (radius 20): it passes X60 Y160, 10 mm from the disc's centre.
    let r = run(&m, &format!("{START}G2 X80 Y140 I20 J0 E2\n"));
    after_refusal(&m, &sim, &r);
    let p = m.position().toolhead;
    println!("stopped at {p:?}");
    let _ = m.shutdown();
    drop(m);
    sim.stop();

    // After `M400` a full circle (G3, centre X60 Y110) that crosses the
    // disc late: chords of the refused line ran before the crossing chord
    // was refused, so the toolhead is well away from the arc's start X40
    // Y140 (the job text claims nothing about the line as a whole).
    let (m, sim) = up(&cfg);
    let r = run(
        &m,
        &format!("{START}M400\nG3 X40 Y140 I20 J-30 E5 F600\nG1 X100 Y100\n"),
    );
    after_refusal(&m, &sim, &r);
    let JobState::Failed(why) = &r.status.state else {
        unreachable!()
    };
    assert!(why.starts_with("line 11: refused; the job stops"), "{why}");
    let p = m.position().toolhead.map(Option::unwrap);
    println!("late crossing: stopped at {p:?}");
    assert!(
        (p[0] - 40.0).hypot(p[1] - 140.0) > 20.0,
        "{p:?}: no chord of the arc ran"
    );
    let _ = m.shutdown();
    drop(m);
    sim.stop();
}

/// A macro whose move crosses the disc: the same refusal through the
/// macro's expansion. A macro that moves (and waits) before its crossing
/// `G1`: that motion ran, the job stops at the crossing move.
#[test]
fn macro_move_across_the_disc() {
    let cfg = config(
        "macro",
        "gcode-macro \"ACROSS\" {\n    gcode \"G1 X80 Y150 F6000\"\n}\n",
    );
    let (m, sim) = up(&cfg);
    let r = run(&m, &format!("{START}ACROSS\nG1 X100 Y100\n"));
    after_refusal(&m, &sim, &r);
    let _ = m.shutdown();
    drop(m);
    sim.stop();

    let cfg = config(
        "macro-late",
        "gcode-macro \"ACROSS\" {\n    gcode \"\"\"\nG1 X40 Y170 F6000\nM400\nG1 X80 Y150\n\"\"\"\n}\n",
    );
    let (m, sim) = up(&cfg);
    let r = run(&m, &format!("{START}M400\nACROSS\nG1 X100 Y100\n"));
    after_refusal(&m, &sim, &r);
    let JobState::Failed(why) = &r.status.state else {
        unreachable!()
    };
    assert!(why.starts_with("line 11: "), "{why}");
    assert!(why.contains("G1 X80 Y150: refused; the job stops"), "{why}");
    let p = m.position().toolhead.map(Option::unwrap);
    assert!(
        (p[0] - 40.0).abs() < 0.01 && (p[1] - 170.0).abs() < 0.01,
        "{p:?}: the macro's first move did not run"
    );
    let _ = m.shutdown();
    drop(m);
    sim.stop();
}

/// Exclude-object rejoin: objects A (left of the disc), B (above it) and
/// C (right of it), printed A, B, C, each with its travel inside its
/// markers, so the path goes around the disc; B excluded. The rejoin goes
/// straight from A's end to where C starts, across the disc: refused, so
/// excluding B makes the job fail where the sliced path ran.
#[test]
fn exclude_object_rejoin_across_the_disc() {
    let cfg = config("exclude", "");
    let obj = |n: &str, x: f64, y: f64| {
        format!(
            "EXCLUDE_OBJECT_DEFINE NAME={n} CENTER={x},{y} POLYGON=[[{},{}],[{},{}],[{},{}],[{},{}]]\n",
            x - 3.0,
            y - 3.0,
            x + 3.0,
            y - 3.0,
            x + 3.0,
            y + 3.0,
            x - 3.0,
            y + 3.0
        )
    };
    // The travel into each object inside its markers (as some slicers
    // write it): an excluded object's travel goes with it.
    let print = |n: &str, x: f64, y: f64| {
        format!(
            "EXCLUDE_OBJECT_START NAME={n}\nG1 X{} Y{} F6000\nG1 X{} Y{} E0.5 F1500\nEXCLUDE_OBJECT_END NAME={n}\n",
            x - 2.0,
            y,
            x + 2.0,
            y
        )
    };
    let text = format!(
        "{}{}{}M104 S200\nM140 S60\nG28\nM109 S200\nG90\nM83\nG1 Z0.3 F600\nG1 X38 Y120 F6000\n{}{}{}G1 X100 Y100\n",
        obj("A", 40.0, 150.0),
        obj("B", 60.0, 175.0),
        obj("C", 80.0, 150.0),
        print("A", 40.0, 150.0),
        print("B", 60.0, 175.0),
        print("C", 80.0, 150.0),
    );
    // Without exclusion the path goes around the disc: it runs to the end.
    let (m, sim) = up(&cfg);
    let r = run(&m, &text);
    assert_eq!(r.status.state, JobState::Done, "{:?}", r.output);
    let _ = m.shutdown();
    drop(m);
    sim.stop();
    // B excluded before the job starts.
    let (m, sim) = up(&cfg);
    let r = run(
        &m,
        &text.replacen("M104 S200\n", "EXCLUDE_OBJECT NAME=B\nM104 S200\n", 1),
    );
    after_refusal(&m, &sim, &r);
    let _ = m.shutdown();
    drop(m);
    sim.stop();
}
