// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Extended G-code macros on the simulated Ender 3 (the test fixture
//! config plus macro nodes), in virtual time: control flow, lazy
//! evaluation against live state, modes restored, the caps, calls between
//! macros, a print file calling a macro, pause and cancel inside a macro
//! loop, and the shipped `PA_TOWER` as the job.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_gcode::job::{Job, JobOptions, JobState, JobStatus};
use kiseki_gcode::{GcodeError, Interpreter, parse_line};
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::{Machine, MachineOptions, State};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The fixture printer with `extra` (macro nodes) after it.
fn config(test: &str, extra: &str) -> PrinterConfig {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("gcode-macros-{test}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("top.kdl"),
        format!("format-version 1\ninclude \"ender3-skr-mini-test-fixture.kdl\"\n{extra}"),
    )
    .unwrap();
    kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            dir.join("top.kdl"),
            &LoadOptions {
                board_dirs: vec![root().join("configs/boards")],
                include_dirs: vec![root().join("configs/printers")],
                ..Default::default()
            },
        )
        .unwrap_or_else(|e| panic!("{e}")),
    )
}

fn up(cfg: &PrinterConfig, seed: u64) -> (Machine, SimPrinter) {
    let (sim, links) = SimPrinter::spawn(
        cfg,
        &SimOptions {
            clock: Some(kiseki_time::World::new(seed)),
            start: Some([100.0, 100.0, 10.0]),
            ..SimOptions::default()
        },
    )
    .unwrap();
    let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    (m, sim)
}

fn down(m: Machine, sim: SimPrinter) {
    let _ = m.shutdown();
    drop(m);
    sim.stop();
}

fn mac(name: &str, body: &str) -> String {
    format!("gcode-macro \"{name}\" {{\n    gcode #\"\"\"\n{body}\n        \"\"\"#\n}}\n")
}

/// Run lines on a fresh machine; output and the first error.
fn run(
    cfg: &PrinterConfig,
    it: &mut Interpreter,
    lines: &[&str],
) -> (Vec<String>, Option<String>, Machine, SimPrinter) {
    let (m, sim) = up(cfg, 7);
    let mut out = Vec::new();
    let mut err = None;
    for (i, l) in lines.iter().enumerate() {
        match it.run_line(&m, l, i + 1) {
            Ok(o) => out.extend(o),
            Err(e) => {
                err = Some(e.to_string());
                break;
            }
        }
    }
    let _ = m.wait_idle();
    (out, err, m, sim)
}

#[test]
fn control_flow_and_lazy_state() {
    let extra = mac(
        "FLOW",
        r#"
        LET n=0 seen=""
        WHILE {n < 5}
          IF {n == 0}
            ECHO zero
          ELSEIF {n % 2 == 1}
            LET k=0
            WHILE {k < 2}
              ECHO odd {n}.{k}
              LET k={k + 1}
            END
          ELSE
            ECHO even {n}
          END
          LET n={n + 1}
        END
        ECHO homed before {printer.toolhead.homed.z}
        G28
        IF {printer.toolhead.homed.z}
          ECHO homed after {printer.toolhead.homed.z} at Z{printer.toolhead.position.z > 0}
        END
        M104 S60
        M400
        IF {printer.heaters.hotend.target == 60}
          ECHO target {printer.heaters.hotend.target}
        END
        M109 S60
        IF {printer.heaters.hotend.temp > 55}
          ECHO hot
        END
        M104 S0
        ECHO {round(1 / 3, 4)} {2.50} {0.1 + 0.2} {true} {"text"} {1 / 4}"#,
    );
    let cfg = config("flow", &extra);
    let mut it = Interpreter::default();
    let (out, err, m, sim) = run(&cfg, &mut it, &["flow"]);
    assert_eq!(err, None);
    let text = out.join("\n");
    assert!(
        text.starts_with("zero\nodd 1.0\nodd 1.1\neven 2\nodd 3.0\nodd 3.1\neven 4\n"),
        "{text}"
    );
    assert!(text.contains("homed before false"), "{text}");
    assert!(text.contains("homed after true at Ztrue"), "{text}");
    assert!(text.contains("target 60"), "{text}");
    assert!(text.contains("\nhot\n"), "{text}");
    assert!(text.ends_with("0.3333 2.5 0.3 true text 0.25"), "{text}");
    down(m, sim);
}

/// `homed.all` and the pair shortcuts follow the axes as they home, under
/// both the toolhead and the short `printer.homed.*` forms.
#[test]
fn homed_all_and_pairs_follow_the_axes() {
    let extra = mac(
        "HOMED",
        r#"
        ECHO all {printer.toolhead.homed.all} xy {printer.homed.xy} xz {printer.toolhead.homed.xz} yz {printer.toolheads.t0.homed.yz}
        G28 X
        ECHO all {printer.toolhead.homed.all} xy {printer.homed.xy} xz {printer.homed.xz} yz {printer.homed.yz}
        G28 Y
        ECHO all {printer.toolhead.homed.all} xy {printer.homed.xy} xz {printer.toolhead.homed.xz} yz {printer.homed.yz}
        G28 Z
        ECHO all {printer.toolhead.homed.all} xy {printer.homed.xy} xz {printer.homed.xz} yz {printer.homed.yz} axes {printer.homed.x} {printer.homed.y} {printer.homed.z}"#,
    );
    let cfg = config("homed", &extra);
    let mut it = Interpreter::default();
    let (out, err, m, sim) = run(&cfg, &mut it, &["homed"]);
    assert_eq!(err, None);
    assert_eq!(
        out.join("\n"),
        "all false xy false xz false yz false\n\
         all false xy false xz false yz false\n\
         all false xy true xz false yz false\n\
         all true xy true xz true yz true axes true true true"
    );
    down(m, sim);
}

#[test]
fn modes_are_restored_on_end_abort_and_failure() {
    let extra = [
        mac("SETS", "        G91\n        M83\n        G1 Z1"),
        mac(
            "ABORTS",
            "        G91\n        M83\n        ABORT stop here {1 + 1}",
        ),
        mac("FAILS", "        G91\n        M83\n        M104 S9999"),
        mac("RUNERR", "        M83\n        G1 Z{1 / 0}"),
        "gcode-macro \"KEEPS\" restore-modes=#false {\n    gcode \"G91\\nM83\"\n}\n".into(),
    ]
    .concat();
    let cfg = config("modes", &extra);
    let mut it = Interpreter::default();
    let (_, err, m, sim) = run(&cfg, &mut it, &["G28", "SETS"]);
    assert_eq!(err, None);
    assert!(it.absolute && !it.relative_e);
    let e = it.run_line(&m, "ABORTS", 5).unwrap_err().to_string();
    assert!(
        e.contains("ABORTS (") && e.contains("ABORT: stop here 2"),
        "{e}"
    );
    assert!(it.absolute && !it.relative_e);
    let e = it.run_line(&m, "FAILS", 6).unwrap_err();
    assert!(
        matches!(
            &e,
            GcodeError::Macro {
                source: Some(_),
                ..
            }
        ),
        "{e}"
    );
    assert!(e.to_string().contains("M104 S9999"), "{e}");
    assert!(it.absolute && !it.relative_e);
    let e = it.run_line(&m, "RUNERR", 7).unwrap_err().to_string();
    assert!(
        e.contains("RUNERR (") && e.contains("top.kdl:") && e.contains("division by zero"),
        "{e}"
    );
    assert!(!it.relative_e);
    it.run_line(&m, "KEEPS", 8).unwrap();
    assert!(!it.absolute && it.relative_e);
    down(m, sim);
}

#[test]
fn the_while_cap_calls_and_depth() {
    let mut extra = mac(
        "SPIN",
        "        LET n=0\n        WHILE {true}\n          LET n={n + 1}\n        END",
    );
    // A chain of 9 macros: one level past the cap.
    for i in 1..=9 {
        let body = if i < 9 {
            format!("        LV{}", i + 1)
        } else {
            "        ECHO bottom".into()
        };
        extra += &mac(&format!("LV{i}"), &body);
    }
    extra += &mac(
        "CALLER",
        "        ECHO before\n        INNER A=2\n        ECHO after",
    );
    extra += "gcode-macro \"INNER\" {\n    param \"A\" type=\"number\" min=1\n    gcode \"ECHO inner {A * 10}\\nG91\"\n}\n";
    let cfg = config("caps", &extra);
    let mut it = Interpreter::default();
    let (out, err, m, sim) = run(&cfg, &mut it, &["CALLER"]);
    assert_eq!(err, None);
    assert_eq!(out.join("\n"), "before\ninner 20\nafter");
    assert!(it.absolute, "INNER's G91 is undone when it ends");
    let e = it.run_line(&m, "SPIN", 2).unwrap_err().to_string();
    assert!(
        e.contains("SPIN (")
            && e.contains("WHILE on line")
            && e.contains("100000 WHILE passes in all"),
        "{e}"
    );
    let e = it.run_line(&m, "LV1", 3).unwrap_err().to_string();
    assert!(
        e.contains("nested deeper than 8") && e.contains("called from LV1"),
        "{e}"
    );
    let e = it.run_line(&m, "INNER A=0", 4).unwrap_err().to_string();
    assert!(e.contains("below its minimum 1"), "{e}");
    let e = it.run_line(&m, "INNER B=1", 5).unwrap_err().to_string();
    assert!(e.contains("unknown parameter `B`"), "{e}");
    let e = it.run_line(&m, "INNER", 6).unwrap_err().to_string();
    assert!(e.contains("A is required"), "{e}");
    down(m, sim);
}

/// `{` outside a macro means what it meant before: `M117 {x}` is skipped
/// as a harmless display line; a move with braces is a parse error.
#[test]
fn braces_outside_macros_are_unchanged() {
    let cfg = config("braces", &mac("X", "        G28"));
    let mut it = Interpreter::default();
    let (out, err, m, sim) = run(&cfg, &mut it, &["M117 {x}"]);
    assert_eq!(err, None, "{out:?}");
    assert!(parse_line("G1 X{1}").is_err());
    assert!(matches!(
        parse_line("M117 {x}"),
        Ok(Some(kiseki_gcode::Command::Unknown(_)))
    ));
    down(m, sim);
}

/// The G1 lines of a macro loop stay one lookahead run, as the same lines
/// in a file.
#[test]
fn a_loop_of_moves_is_one_run_like_a_file() {
    let body = r#"
        LET i=0
        WHILE {i < 40}
          G1 X{50 + (i % 2) * 20} Y{50 + i} F6000
          LET i={i + 1}
        END"#;
    let cfg = config("run", &mac("ZIG", body));
    let mut it = Interpreter::default();
    let (_, err, m, sim) = run(&cfg, &mut it, &["G28", "G1 X50 Y50 Z1 F6000", "M400"]);
    assert_eq!(err, None);
    let a = m.motion_stats();
    it.run_line(&m, "ZIG", 9).unwrap();
    m.wait_idle().unwrap();
    let b = m.motion_stats();
    it.run_line(&m, "G1 X50 Y50 F6000", 10).unwrap();
    m.wait_idle().unwrap();
    let c = m.motion_stats();
    for i in 0..40 {
        let l = format!("G1 X{} Y{} F6000", 50 + (i % 2) * 20, 50 + i);
        it.run_line(&m, &l, 11 + i).unwrap();
    }
    m.wait_idle().unwrap();
    let d = m.motion_stats();
    assert_eq!(
        (b.runs - a.runs, b.stops - a.stops, b.moves - a.moves),
        (1, 0, 39)
    );
    assert_eq!(
        (d.runs - c.runs, d.stops - c.stops, d.moves - c.moves),
        (1, 0, 39)
    );
    assert!((b.planned_s - a.planned_s - (d.planned_s - c.planned_s)).abs() < 1e-6);
    down(m, sim);
}

fn job(text: &str) -> Job {
    Job::from_text(
        "t.gcode",
        text.to_string(),
        JobOptions {
            status_interval: Duration::from_millis(100),
            ..JobOptions::default()
        },
    )
}

/// A print file calls a macro: its lines run in the job, its moves count.
#[test]
fn a_print_file_calls_a_macro() {
    let cfg = config(
        "file",
        &mac(
            "SQUARE",
            "        G1 X60 Y50 F6000\n        G1 X60 Y60\n        ECHO square {printer.job.state}\n        G91",
        ),
    );
    let (m, sim) = up(&cfg, 3);
    let r = job("G28\nG1 X50 Y50 Z2 F6000\nSQUARE\nG1 X50 Y50\n").run(&m, |_| {});
    assert_eq!(r.status.state, JobState::Done, "{:?}", r.output);
    assert!(
        r.output.iter().any(|o| o == "square running"),
        "{:?}",
        r.output
    );
    assert!(r.interpreter.absolute);
    // An unknown macro is still an unknown command.
    let r = job("G28\nNOT_A_MACRO X=1\n").run(&m, |_| {});
    assert!(matches!(r.status.state, JobState::Failed(_)));
    // A failing macro line fails the job with the macro's location.
    let cfg2 = config("file-fail", &mac("BAD", "        G1 X{1 / 0}"));
    down(m, sim);
    let (m, sim) = up(&cfg2, 4);
    let r = job("G28\nBAD\n").run(&m, |_| {});
    match &r.status.state {
        JobState::Failed(e) => assert!(
            e.contains("line 2") && e.contains("BAD (") && e.contains("division by zero"),
            "{e}"
        ),
        s => panic!("{s:?}"),
    }
    down(m, sim);
}

/// `printer.job.objects`: the file's labels, each object's bounds and the
/// union over all, read ahead so the first line of the job sees them.
#[test]
fn job_objects_bounds() {
    let extra = mac(
        "OBJECTS",
        r#"
        ECHO count {printer.job.objects.count}
        ECHO all {printer.job.objects.all.x.min} {printer.job.objects.all.x.max} {printer.job.objects.all.y.min} {printer.job.objects.all.y.max} {printer.job.objects.all.z.min} {printer.job.objects.all.z.max}
        ECHO all_center {printer.job.objects.all.x.center} {printer.job.objects.all.y.center} {printer.job.objects.all.z.center}
        ECHO a {printer.job.objects.0.x.min} {printer.job.objects.0.x.max} {printer.job.objects.0.y.min} {printer.job.objects.0.y.max} {printer.job.objects.0.z.min} {printer.job.objects.0.z.max}
        ECHO b_center {printer.job.objects.1.x.center} {printer.job.objects.1.y.center} {printer.job.objects.1.z.center}"#,
    );
    let cfg = config("objects", &extra);
    let (m, sim) = up(&cfg, 8);
    m.set_extrusion_guard(Arc::new(kiseki_machine::AllowExtrusion));
    let text = "\
EXCLUDE_OBJECT_DEFINE NAME=a CENTER=10,20 POLYGON=[[0,0],[20,0],[20,40],[0,40]]\n\
EXCLUDE_OBJECT_DEFINE NAME=b CENTER=50,20 POLYGON=[[40,0],[60,0],[60,40],[40,40]]\n\
OBJECTS\n\
G28\nG90\nM82\n\
G1 X5 Y5 Z0.2\n\
EXCLUDE_OBJECT_START NAME=a\n\
G1 X15 Y10 Z0.2 E1\n\
G1 X5 Y30 Z10 E2\n\
EXCLUDE_OBJECT_END\n\
EXCLUDE_OBJECT_START NAME=b\n\
G1 X50 Y20 Z0.2\n\
G1 X45 Y10 Z0.2 E3\n\
G1 X55 Y30 Z5 E4\n\
EXCLUDE_OBJECT_END\n\
OBJECTS\n";
    let r = job(text).run(&m, |_| {});
    assert_eq!(r.status.state, JobState::Done, "{:?}", r.output);
    let out = r.output.join("\n");
    // Once before the moves and once after: the data is read ahead.
    for line in [
        "count 2",
        "all 0 60 0 40 0.2 10",
        "all_center 30 20 5.1",
        "a 0 20 0 40 0.2 10",
        "b_center 50 20 2.6",
    ] {
        assert_eq!(out.matches(line).count(), 2, "{line:?} in {out:?}");
    }
    down(m, sim);
}

/// Reading `printer.job.objects` where there is nothing to read is an
/// error that says why: no labels, an index past the end, a missing bound,
/// a file that was not read ahead. Outside a job `count` is 0.
#[test]
fn job_objects_errors() {
    let extra = [
        mac("PAST", "        ECHO {printer.job.objects.5.x.min}"),
        mac("ALLX", "        ECHO {printer.job.objects.all.x.min}"),
        mac("ZERO", "        ECHO {printer.job.objects.0.x.min}"),
        mac("CNT", "        ECHO count {printer.job.objects.count}"),
        mac("NOZ", "        ECHO {printer.job.objects.0.z.max}"),
        mac("NOX", "        ECHO {printer.job.objects.0.x.max}"),
    ]
    .concat();
    let cfg = config("objects-errors", &extra);
    let (m, sim) = up(&cfg, 9);
    m.set_extrusion_guard(Arc::new(kiseki_machine::AllowExtrusion));
    let failed = |j: Job| match j.run(&m, |_| {}).status.state {
        JobState::Failed(e) => e,
        s => panic!("{s:?}"),
    };
    let labelled = "EXCLUDE_OBJECT_DEFINE NAME=a POLYGON=[[0,0],[4,0],[4,4]]\n";
    // Index past the end.
    let e = failed(job(&format!("{labelled}PAST\n")));
    assert!(e.contains("the job has 1 object(s)"), "{e}");
    // A file without labels: the hint, for `all` and for an index.
    for call in ["ALLX", "ZERO"] {
        let e = failed(job(&format!("G28\n{call}\n")));
        assert!(e.contains("labels no objects"), "{call}: {e}");
    }
    // A missing Z bound (no extruding move in the object).
    let e = failed(job(&format!("{labelled}NOZ\n")));
    assert!(e.contains("has no z bound"), "{e}");
    // An object with START/END but no DEFINE has no X/Y bound.
    let e = failed(job(
        "G28\nG90\nM82\nEXCLUDE_OBJECT_START NAME=b\nG1 X5 Y5 Z0.4 E1\nEXCLUDE_OBJECT_END\nNOX\n",
    ));
    assert!(e.contains("has no x bound"), "{e}");
    // A job over a stream was not read ahead: not "0 objects".
    let stream = Job::from_reader(
        "stream",
        Box::new(std::io::Cursor::new(b"CNT\n".to_vec())),
        None,
        None,
        JobOptions::default(),
    );
    let e = failed(stream);
    assert!(e.contains("not read ahead"), "{e}");
    // Outside a job, `count` is 0.
    let mut it = Interpreter::default();
    let out = it.run_line(&m, "CNT", 1).unwrap();
    assert_eq!(out.as_deref(), Some("count 0"));
    down(m, sim);
}

const LOOP: &str = r#"
        G28
        G1 X50 Y50 Z2 F6000
        M83
        LET i=0
        WHILE {i < 200}
          G1 X{50 + (i % 2) * 30} Y{50 + (i % 40)} F3000
          LET i={i + 1}
        END
        ECHO loop done"#;

/// Pause inside a macro loop: the job pauses at the next step, and on
/// resume the loop goes on to its end.
#[test]
fn pause_and_resume_inside_a_macro_loop() {
    let cfg = config("pause", &mac("LOOP", LOOP));
    let (m, sim) = up(&cfg, 5);
    let j = Job::macro_call(
        "LOOP",
        JobOptions {
            status_interval: Duration::from_millis(100),
            ..JobOptions::default()
        },
    );
    let h = j.handle();
    let mut paused_seen = false;
    let mut asked = false;
    let r = j.run(&m, |st: &JobStatus| {
        if !asked && st.elapsed > Duration::from_secs(3) {
            asked = true;
            h.pause();
        }
        if st.state == JobState::Paused && !paused_seen {
            paused_seen = true;
            h.resume();
        }
    });
    assert!(paused_seen);
    assert_eq!(r.status.state, JobState::Done, "{:?}", r.output);
    assert_eq!(r.output.last().map(String::as_str), Some("loop done"));
    assert!(
        !r.interpreter.relative_e,
        "M83 restored after the job's macro"
    );
    down(m, sim);
}

#[test]
fn cancel_inside_a_macro_loop() {
    let cfg = config("cancel", &mac("LOOP", LOOP));
    let (m, sim) = up(&cfg, 6);
    let j = Job::macro_call("LOOP", JobOptions::default());
    let h = j.handle();
    let r = j.run(&m, |st: &JobStatus| {
        if st.elapsed > Duration::from_secs(3) {
            h.cancel();
        }
    });
    assert_eq!(r.status.state, JobState::Cancelled);
    assert!(!r.output.iter().any(|o| o == "loop done"));
    assert!(!r.interpreter.relative_e);
    m.wait_idle().unwrap();
    down(m, sim);
}

/// A macro called by a file line, its steps slow moves (10 s each): a
/// cancel 5 s in, between two steps with the planner full, is acted on
/// within about 100 ms as between file lines (K-826; was: when the queue
/// took the next step's move, about 10.9 s).
#[test]
fn a_cancel_between_macro_steps_with_the_planner_full_is_acted_on_within_100_ms() {
    let cfg = config(
        "room",
        &mac(
            "SLOW",
            "
        G1 X150 F600
        G1 X50 F600
        G1 X150 F600
        G1 X50 F600",
        ),
    );
    let (m, sim) = up(&cfg, 94);
    Interpreter::default()
        .run(&m, "G28\nG1 Z5 F3000\nM400\n".as_bytes(), |_| {})
        .unwrap();
    let clk = m.clock().clone();
    let j = Job::from_text(
        "room.gcode",
        "G1 X50 Y50 F6000\nSLOW\nG1 X20 F6000\n".into(),
        JobOptions {
            status_interval: Duration::from_millis(100),
            ..JobOptions::default()
        },
    );
    let h = j.handle();
    let t0 = clk.now();
    let cancel = {
        let clk = clk.clone();
        m.clock()
            .spawn("room-test", move || {
                clk.sleep(Duration::from_secs(5));
                h.cancel();
            })
            .unwrap()
    };
    let mut cancelling_at = None;
    let r = j.run(&m, |s: &JobStatus| {
        if s.state == JobState::Cancelling && cancelling_at.is_none() {
            cancelling_at = Some(clk.elapsed(t0));
        }
    });
    cancel.join().unwrap();
    assert_eq!(r.status.state, JobState::Cancelled, "{:?}", r.output);
    let at = cancelling_at.expect("never Cancelling");
    assert!(
        at < Duration::from_millis(5300),
        "the cancel at 5 s was acted on only at {at:?}"
    );
    down(m, sim);
}

/// A macro job paused in the drain before its `M400`: the executed point
/// (`done`) never goes backwards (K-819 delta review D2: it went to the
/// call line's start, 0 lines, while Paused), and the macro's progress
/// is kept.
#[test]
fn a_macro_job_paused_before_m400_keeps_its_done_point() {
    let body = "
        G28
        G1 X50 Y50 Z5 F6000
        PROGRESS {0.5} half
        G1 X150 F600
        M400
        PROGRESS {0.9} nearly
        G1 X60 F6000";
    let cfg = config("mjpause", &mac("MJ", body));
    let (m, sim) = up(&cfg, 7);
    let j = Job::macro_call(
        "MJ",
        JobOptions {
            status_interval: Duration::from_millis(100),
            ..JobOptions::default()
        },
    );
    let h = j.handle();
    let (mut asked, mut resumed, mut paused_seen) = (false, false, false);
    let mut paused_since = None::<Duration>;
    let mut last_done = (0usize, 0u64);
    let mut backwards = Vec::new();
    let r = j.run(&m, |st: &JobStatus| {
        if !asked
            && st.read.progress.is_some_and(|p| p >= 0.5)
            && st.elapsed > Duration::from_secs(1)
        {
            asked = true;
            h.pause();
        }
        let d = (st.done.lines, st.done.bytes);
        if d < last_done {
            backwards.push((format!("{:?}", st.state), last_done, d));
        }
        last_done = d;
        if st.state == JobState::Paused {
            paused_seen = true;
            assert_eq!(st.done.progress, Some(0.5), "{st:?}");
            let p = *paused_since.get_or_insert(st.paused);
            if st.paused >= p + Duration::from_secs(1) && !resumed {
                resumed = true;
                h.resume();
            }
        }
    });
    assert!(paused_seen, "never Paused");
    assert_eq!(r.status.state, JobState::Done, "{:?}", r.output);
    assert!(backwards.is_empty(), "done went backwards: {backwards:?}");
    down(m, sim);
}

/// The shipped tower (from `ender3-skr-mini-eddy.kdl`) as the job on the
/// simulated Ender: runs to the end; the advance set at each layer is the
/// formula's; the filament fed is the geometry's; progress rises to 1;
/// the modes are restored; the moves after the first layers are one run.
#[test]
fn the_pa_tower_as_the_job() {
    let eddy = PrinterConfig::load(
        root().join("configs/printers/ender3-skr-mini-eddy.kdl"),
        &LoadOptions::default(),
    )
    .unwrap();
    let mut cfg = config("tower", "");
    cfg.macros = eddy.macros.clone();
    let (m, sim) = up(&cfg, 9);
    let mut it = Interpreter::default();
    for (i, l) in ["G28", "M104 S205", "M109 S205"].iter().enumerate() {
        it.run_line(&m, l, i + 1).unwrap();
    }
    let (start, end, height, layer, size) = (0.02, 0.1, 4.0, 0.25, 20.0);
    let line = format!(
        "PA_TOWER START={start} END={end} HEIGHT={height} LAYER={layer} SIZE={size} FEED=40"
    );
    let j = Job::macro_call(
        line,
        JobOptions {
            status_interval: Duration::from_millis(100),
            ..JobOptions::default()
        },
    );
    let mut fractions = Vec::new();
    // Advance in force when the toolhead is at each layer height.
    let mut seen: Vec<(f64, f64)> = Vec::new();
    let before = m.motion_stats();
    let r = j.run(&m, |st: &JobStatus| {
        fractions.push(st.fraction().unwrap_or(0.0));
        if let Some(z) = st.z {
            seen.push((z, m.shaping().advance));
        }
    });
    let after = m.motion_stats();
    assert_eq!(r.status.state, JobState::Done, "{:?}", r.output);
    let layers = 16.0;
    assert!(
        r.output
            .iter()
            .any(|o| o.starts_with("PA tower done: 16 layers, PA 0.02 at Z0.25 to 0.1 at Z4")),
        "{:?}",
        r.output
    );
    // Progress rises to 1 and never falls.
    assert!(
        fractions.windows(2).all(|w| w[1] >= w[0] - 1e-12),
        "{fractions:?}"
    );
    assert_eq!(fractions.last().copied(), Some(1.0));
    // Filament: the prime line (two sides' worth) and 4 sides a layer.
    let de = size * 0.45 * layer / (std::f64::consts::PI * 1.75 * 1.75 / 4.0);
    assert!(
        (r.interpreter.e - (2.0 + 4.0 * layers) * de).abs() < 1e-3,
        "{}",
        r.interpreter.e
    );
    // Modes restored (absolute E as at the start).
    assert!(!r.interpreter.relative_e && r.interpreter.absolute);
    // The last value set is END.
    assert!((m.shaping().advance - end).abs() < 1e-9);
    // The advance in force never leaves the tower's range (the exact
    // per-layer values: `the_pa_tower_sets_the_formula_on_every_layer`).
    for (z, k) in &seen {
        assert!(
            (*k >= start - 1e-9 && *k <= end + 1e-9) || *k == 0.0,
            "z {z}: advance {k}"
        );
    }
    // One continuous run once advance is on (the first change from off
    // waits for the queue: a stop there is allowed), plus the setup.
    let runs = after.runs - before.runs;
    assert!(runs <= 4, "runs {runs}");
    assert!(
        after.stops - before.stops <= 1,
        "stops {}",
        after.stops - before.stops
    );
    it.run_line(&m, "M104 S0", 9).unwrap();
    down(m, sim);
}

/// A macro typed on the console while a job prints: its lines go through
/// the console allow-list one by one (a heater line runs, a move is
/// refused with the macro's location).
#[test]
fn a_console_macro_during_a_job_obeys_the_allow_list() {
    use std::sync::{Arc, Mutex};
    let extra = [
        mac("LOOP", LOOP),
        mac("WARM", "        M106 S128\n        ECHO warming"),
        mac("NUDGE", "        M106 S0\n        G1 X1"),
    ]
    .concat();
    let cfg = config("console", &extra);
    let (m, sim) = up(&cfg, 8);
    let j = Job::macro_call("LOOP", JobOptions::default());
    let h = j.handle();
    let answers: Arc<Mutex<Vec<String>>> = Arc::default();
    let mut sent = false;
    let r = j.run(&m, |st: &JobStatus| {
        if !sent && st.elapsed > Duration::from_secs(2) {
            sent = true;
            for l in ["WARM", "NUDGE"] {
                let a = answers.clone();
                h.inject(
                    l,
                    Box::new(move |r| {
                        a.lock().unwrap().push(match r {
                            Ok(o) => format!("ok {}", o.join("|")),
                            Err(e) => format!("err {e}"),
                        });
                    }),
                );
            }
        }
    });
    assert_eq!(r.status.state, JobState::Done);
    let a = answers.lock().unwrap().clone();
    assert_eq!(a[0], "ok warming");
    assert!(
        a[1].starts_with("err NUDGE (") && a[1].contains("G1 X1") && a[1].contains("not allowed"),
        "{}",
        a[1]
    );
    down(m, sim);
}

/// Nested empty loops: one budget of `WHILE` passes for the whole run
/// (review finding 2), so a spin of any nesting ends after a bounded
/// number of steps; and every `next` does exactly one step, so a caller
/// that looks at its stop events before every `next` looks at them before
/// every step (the loops of the job, the console and the interpreter all
/// do: the tests below and `cancel_inside_a_macro_loop`).
#[test]
fn a_spin_is_bounded_and_every_step_is_a_check_point() {
    use kiseki_config::macros::MAX_WHILE_PASSES;
    use kiseki_gcode::macros::{MacroRun, Yield};
    let extra = [
        mac(
            "NEST",
            "        LET i=0\n        WHILE {i < 1000}\n          LET j=0\n          WHILE {j < 1000}\n            LET j={j + 1}\n          END\n          LET i={i + 1}\n        END",
        ),
        mac("OUTER", "        LET k=0\n        WHILE {k < 3}\n          NEST\n          LET k={k + 1}\n        END"),
    ]
    .concat();
    let cfg = config("budget", &extra);
    let (m, sim) = up(&cfg, 12);
    let mut it = Interpreter::default();
    for name in ["NEST", "OUTER"] {
        let def = cfg.macros.get(name).unwrap().clone();
        let mut run = MacroRun::start(def, &[], &m, &it, "none").unwrap();
        let mut calls = 0u64;
        let err = loop {
            let before = run.steps();
            match run.next(&m, &mut it, "none") {
                Ok(Some(y)) => {
                    assert_eq!(run.steps(), before + 1, "one step per next");
                    assert_eq!(y, Yield::Step);
                }
                Ok(None) => panic!("{name}: a million passes ran to the end"),
                Err(e) => break e,
            }
            calls += 1;
            assert!(
                calls < 10 * u64::from(MAX_WHILE_PASSES),
                "{name}: unbounded"
            );
        };
        assert!(err.contains("100000 WHILE passes in all"), "{err}");
        // The inner loop's pass is three steps (WHILE, LET, END).
        assert!(
            run.steps() <= 3 * u64::from(MAX_WHILE_PASSES) + 2000,
            "{}",
            run.steps()
        );
        run.unwind(&mut it);
    }
    down(m, sim);
}

/// A console macro that spins in nested loops while a job prints ends on
/// the job's cancel (review findings 2 and 7) after it has started: it
/// looks at the flag before every step, not once at its start. The
/// macro's first step sets the G-code offset (an allowed immediate
/// command, a cell the job shares); a watcher thread raises the cancel
/// only once it sees the offset, so the macro has provably run steps. The
/// spin that follows is the full `WHILE` budget with a costly body (over a
/// second), against a watcher that reads one cell without waiting on the
/// virtual clock; a macro with no per-step check would run it out and end
/// on the budget instead.
#[test]
fn a_console_macro_during_a_job_ends_on_cancel() {
    use std::sync::{Arc, Mutex};
    let extra = [
        mac("LOOP", LOOP),
        mac(
            "SPIN",
            "        SET_GCODE_OFFSET X=0.1\n        LET i=0\n        WHILE {i < 1000}\n          LET j=0\n          WHILE {j < 1000}\n            LET x={sqrt(2) * sqrt(3) * sqrt(5) * sqrt(7) * sqrt(11) * sqrt(13)}\n            LET j={j + 1}\n          END\n          LET i={i + 1}\n        END\n        ECHO spun",
        ),
    ]
    .concat();
    let cfg = config("console-cancel", &extra);
    let (m, sim) = up(&cfg, 13);
    let offset = kiseki_gcode::GcodeOffset::default();
    let j = Job::macro_call(
        "LOOP",
        JobOptions {
            gcode_offset: offset.clone(),
            ..JobOptions::default()
        },
    );
    let h = j.handle();
    let answers: Arc<Mutex<Vec<String>>> = Arc::default();
    let mut sent = false;
    let (r, seen) = std::thread::scope(|sc| {
        let hc = h.clone();
        // A plain thread on purpose: it only reads one cell and never
        // touches the clock, and a participant that spins would hold the
        // virtual world still.
        #[allow(clippy::disallowed_methods)]
        let w = sc.spawn(move || {
            // Iteration cap on the wait.
            for _ in 0..200_000_000u64 {
                if offset.get()[0] != 0.0 {
                    hc.cancel();
                    return true;
                }
                std::hint::spin_loop();
            }
            hc.cancel();
            false
        });
        let r = j.run(&m, |st: &JobStatus| {
            if !sent && st.elapsed > Duration::from_secs(2) {
                sent = true;
                let a = answers.clone();
                h.inject(
                    "SPIN",
                    Box::new(move |r| {
                        a.lock().unwrap().push(match r {
                            Ok(o) => format!("ok {}", o.join("|")),
                            Err(e) => format!("err {e}"),
                        });
                    }),
                );
            }
        });
        #[allow(clippy::disallowed_methods)]
        let seen = w.join().unwrap();
        (r, seen)
    });
    assert!(seen, "the macro never set the offset");
    assert_eq!(r.status.state, JobState::Cancelled);
    let a = answers.lock().unwrap().clone();
    assert_eq!(a.len(), 1, "{a:?}");
    assert!(
        a[0].starts_with("err") && a[0].contains("job cancelled") && !a[0].contains("passes"),
        "{}",
        a[0]
    );
    down(m, sim);
}

/// A fault ends a macro spinning in a loop with no command lines, through
/// the interpreter (console, batch, one-shot modes) as through a job.
#[test]
fn a_fault_ends_a_spinning_macro() {
    let extra = mac(
        "WAIT_FAULT",
        "        LET i=0\n        WHILE {i < 50000}\n          LET i={i + 1}\n        END\n        ECHO ran out",
    );
    let cfg = config("fault-spin", &extra);
    let (m, sim) = up(&cfg, 14);
    let m = std::sync::Arc::new(m);
    let mut it = Interpreter::default();
    // The fault arrives from outside between two steps: the check closure
    // raises it at its 100th look (as an emergency stop from another
    // thread would).
    let mm = m.clone();
    let looks = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
    let l2 = looks.clone();
    it.macro_check = Some(kiseki_gcode::MacroCheck(std::sync::Arc::new(move || {
        if l2.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 100 {
            mm.halt("test fault");
        }
        Ok(())
    })));
    let e = it.run_line(&m, "WAIT_FAULT", 1).unwrap_err().to_string();
    assert!(e.contains("machine faulted"), "{e}");
    assert!(looks.load(std::sync::atomic::Ordering::SeqCst) <= 102);
    it.macro_check = None;
    let m = std::sync::Arc::try_unwrap(m).ok().unwrap();
    down(m, sim);
}

/// The tower's macro, run step by step through an interpreter: the
/// advance each layer sets is exactly the formula's for that layer, set
/// before that layer's first move (review finding 11: a tower that set
/// `END` on every layer would fail here), with a `HEIGHT / LAYER` that is
/// not whole (the top is `LAYER * layers`).
#[test]
fn the_pa_tower_sets_the_formula_on_every_layer() {
    use kiseki_gcode::macros::{MacroRun, Yield};
    let eddy = PrinterConfig::load(
        root().join("configs/printers/ender3-skr-mini-eddy.kdl"),
        &LoadOptions::default(),
    )
    .unwrap();
    let mut cfg = config("tower-formula", "");
    cfg.macros = eddy.macros.clone();
    let (m, sim) = up(&cfg, 10);
    let mut it = Interpreter::default();
    for (i, l) in ["G28", "M104 S205", "M109 S205"].iter().enumerate() {
        it.run_line(&m, l, i + 1).unwrap();
    }
    let (start, end, height, layer) = (0.1, 0.5, 2.0, 0.3);
    let layers = (height / layer + 0.5_f64).floor(); // 7: top at 2.1
    let def = cfg.macros.get("PA_TOWER").unwrap().clone();
    let args = format!(" START={start} END={end} HEIGHT={height} LAYER={layer} SIZE=20 FEED=40");
    let args = kiseki_config::macros::line::args(&args).unwrap();
    let mut run = MacroRun::start(def, &args, &m, &it, "none").unwrap();
    // (advance set, the Z of the next layer move)
    let mut set: Vec<(f64, Option<f64>)> = Vec::new();
    let mut echo = String::new();
    while let Some(y) = run.next(&m, &mut it, "none").unwrap() {
        match y {
            Yield::Line(t) | Yield::Command(t, _) => {
                if let Some(v) = t.strip_prefix("SET_PRESSURE_ADVANCE ADVANCE=") {
                    set.push((v.parse().unwrap(), None));
                } else if let Some(z) = t.strip_prefix("G1 Z").and_then(|r| r.split(' ').next())
                    && let Some(last) = set.last_mut()
                    && last.1.is_none()
                {
                    last.1 = Some(z.parse().unwrap());
                }
                it.run_line(&m, &t, 1).unwrap();
            }
            Yield::Echo(s) => echo = s,
            _ => {}
        }
    }
    m.wait_idle().unwrap();
    assert_eq!(set.len(), layers as usize, "{set:?}");
    for (n, (k, z)) in set.iter().enumerate() {
        let want = start + (end - start) * n as f64 / (layers - 1.0);
        assert!((k - want).abs() < 1e-12, "layer {n}: {k} != {want}");
        let z = z.unwrap();
        assert!(
            (z - layer * (n as f64 + 1.0)).abs() < 1e-9,
            "layer {n} at Z{z}"
        );
        // The guide's reading formula gives the same value at that height.
        let read = start + (end - start) * (z - layer) / (layer * (layers - 1.0));
        assert!((read - k).abs() < 1e-9, "layer {n}: read {read}, set {k}");
    }
    assert!(
        echo.starts_with("PA tower done: 7 layers, PA 0.1 at Z0.3 to 0.5 at Z2.1"),
        "{echo}"
    );
    it.run_line(&m, "M104 S0", 9).unwrap();
    down(m, sim);
}

/// `END=2` (the parameter's `max`) under the Ender's own extruder limits
/// (`ender3-skr-mini-eddy.kdl`: 10 mm/s, 500 mm/s^2): the planner keeps
/// room for the advance and slows the moves; nothing is refused, the
/// tower completes.
#[test]
fn the_pa_tower_at_the_largest_advance_is_slowed_not_refused() {
    let eddy = PrinterConfig::load(
        root().join("configs/printers/ender3-skr-mini-eddy.kdl"),
        &LoadOptions::default(),
    )
    .unwrap();
    let mut cfg = config("tower-max", "");
    cfg.macros = eddy.macros.clone();
    cfg.toolheads[0].extruder = eddy.extruder().cloned().map(|mut x| {
        // The fixture's motor binding, the Ender's limits.
        x.steppers = cfg.extruder().unwrap().steppers.clone();
        x
    });
    cfg.kinematics.max_accel = eddy.kinematics.max_accel;
    let (m, sim) = up(&cfg, 11);
    let mut it = Interpreter::default();
    for (i, l) in ["G28", "M104 S205", "M109 S205"].iter().enumerate() {
        it.run_line(&m, l, i + 1).unwrap();
    }
    let j = Job::macro_call(
        "PA_TOWER START=2 END=2 HEIGHT=2 LAYER=0.2 SIZE=40 FEED=40",
        JobOptions::default(),
    );
    let r = j.run(&m, |_| {});
    assert_eq!(r.status.state, JobState::Done, "{:?}", r.output);
    let al = m.shaped_limits().advance.unwrap();
    // Filament per mm of the tower's line, and the toolhead limits it
    // implies: speed above FEED, acceleration far below 500.
    let ratio = 0.45 * 0.2 / (std::f64::consts::PI * 1.75 * 1.75 / 4.0);
    let v = (al.e_lim - al.reserve) / ratio;
    let a = al.rate / ratio;
    println!(
        "K=2: e_lim {} reserve {} rate {} -> v {v:.1} mm/s, a {a:.1} mm/s^2",
        al.e_lim, al.reserve, al.rate
    );
    assert!(v > 40.0, "{v}");
    assert!(a > 50.0 && a < 100.0, "{a}");
    it.run_line(&m, "M104 S0", 9).unwrap();
    down(m, sim);
}

/// A `LET` with several assignments assigns left to right: each value
/// sees the ones before it on the same line (review finding 1), at load
/// (definite assignment, types) and at run time.
#[test]
fn a_multi_assignment_let_assigns_in_order() {
    let extra = [
        mac("FRESH", "        LET a=1 b={a + 1}\n        ECHO b={b}"),
        mac(
            "AFTER",
            "        LET a=5\n        LET a=1 b={a + 1}\n        ECHO b={b} a={a}",
        ),
        mac(
            "CHAIN",
            "        LET a=2 b={a * 3} c={a + b} a={c * 10}\n        ECHO {a} {b} {c}",
        ),
    ]
    .concat();
    let cfg = config("let-order", &extra);
    let mut it = Interpreter::default();
    let (out, err, m, sim) = run(&cfg, &mut it, &["FRESH", "AFTER", "CHAIN"]);
    assert_eq!(err, None);
    assert_eq!(out, ["b=2", "b=2 a=1", "80 6 8"]);
    down(m, sim);
}

/// Quoted parameter values: from the console, from another macro with a
/// substituted value holding a space, `"`, `;` and `(`, and from a file
/// line; classic G-code lines with a stray `"` are unchanged.
#[test]
fn quoted_values_reach_the_macro_intact() {
    let mut extra = String::from(
        "gcode-macro \"SAY\" {\n    param \"T\" type=\"string\" default=\"-\"\n    param \"N\" type=\"number\" default=0\n    gcode \"ECHO [{T}] {N}\"\n}\n",
    );
    extra += &mac(
        "OUTER",
        r#"        LET msg="Hi \"you\" ; (x) \\ end"
        SAY T="{msg}" N=5
        SAY T={msg}"#,
    );
    let cfg = config("quoted", &extra);
    let mut it = Interpreter::default();
    let (out, err, m, sim) = run(
        &cfg,
        &mut it,
        &[
            r#"SAY T="Hello World""#,
            r#"SAY T="\"""#,
            r#"SAY T="""#,
            r#"SAY T=abc N=2 ; comment "x"#,
            r#"say t="a ; b ( c" n=1 ; real comment"#,
            r#"N10 SAY T="x\\y""#,
        ],
    );
    assert_eq!(err, None, "{out:?}");
    assert_eq!(
        out,
        [
            "[Hello World] 0",
            "[\"] 0",
            "[] 0",
            "[abc] 2",
            "[a ; b ( c] 1",
            "[x\\y] 0"
        ]
    );
    // Through another macro: the value arrives intact, quoted or not
    // (it is handed over as a value, never re-read as a line).
    let o = it.run_line(&m, "OUTER", 7).unwrap();
    assert_eq!(
        o.as_deref(),
        Some("[Hi \"you\" ; (x) \\ end] 5\n[Hi \"you\" ; (x) \\ end] 0")
    );
    let mut it2 = Interpreter::default();
    let cfg2 = config(
        "quoted2",
        &(String::from(
            "gcode-macro \"SAY\" {\n    param \"T\" type=\"string\"\n    gcode \"ECHO [{T}]\"\n}\n",
        ) + &mac(
            "OUTER",
            r#"        LET msg="Hi \"you\" ; (x) \\ end"
        SAY T="{msg}""#,
        )),
    );
    down(m, sim);
    let (out, err, m, sim) = run(&cfg2, &mut it2, &["OUTER"]);
    assert_eq!(err, None);
    assert_eq!(out, [r#"[Hi "you" ; (x) \ end]"#]);
    // Errors refuse the call before any line runs.
    for (l, want) in [
        (r#"SAY T="open ; x"#, "unterminated"),
        (r#"SAY T="a\n""#, "unknown escape `\\n`"),
        (r#"SAY T="a"b"#, "after the closing quote"),
    ] {
        let e = it2.run_line(&m, l, 1).unwrap_err().to_string();
        assert!(e.contains(want), "{l}: {e}");
    }
    // A file line.
    let r = job("SAY T=\"x ; y\" ; c\n").run(&m, |_| {});
    assert!(r.output.iter().any(|o| o == "[x ; y]"), "{:?}", r.output);
    down(m, sim);
    // Classic lines: a `"` is an ordinary character, comments as before.
    assert!(matches!(
        parse_line(r#"M117 5" nozzle ; note"#),
        Ok(Some(kiseki_gcode::Command::Unknown(_)))
    ));
    assert_eq!(
        parse_line(r#"G1 X10 ; say "hi"#).unwrap(),
        parse_line("G1 X10").unwrap()
    );
    assert_eq!(
        parse_line(r#"G1 X10 (a "quote) Y2"#).unwrap(),
        parse_line("G1 X10 Y2").unwrap()
    );
    // Extended commands share the rule; a quoted value is a string, so
    // a number key refuses one.
    assert_eq!(
        parse_line(r#"SET_PRESSURE_ADVANCE ADVANCE=0.1 ; "c"#).unwrap(),
        parse_line("SET_PRESSURE_ADVANCE ADVANCE=0.1").unwrap()
    );
    for l in [
        r#"SET_PRESSURE_ADVANCE ADVANCE="0.1""#,
        r#"SET_FAN_SPEED FAN=part SPEED="0.5""#,
        r#"SET_VELOCITY_LIMIT VELOCITY="100""#,
        r#"SET_GCODE_OFFSET Z="0.1""#,
        r#"FORCE_MOVE X="1""#,
        r#"SET_LED LED=x BRIGHTNESS="1""#,
    ] {
        let e = parse_line(l).unwrap_err();
        assert!(e.contains("a quoted value is a string"), "{l}: {e}");
    }
    assert!(parse_line(r#"SET_INPUT_SHAPER AXIS="X" TYPE="zv""#).is_ok());
    assert_eq!(
        parse_line(r#"SET_FAN_SPEED FAN="part fan" SPEED=0.5"#).unwrap(),
        Some(kiseki_gcode::Command::NamedFan {
            name: "part fan".into(),
            duty: 0.5
        })
    );
    assert!(parse_line(r#"SET_FAN_SPEED FAN="x SPEED=1"#).is_err());
}

/// At run time a quoted value is opaque text: a `{` or `}` in it (typed,
/// or substituted from a string) means nothing. In a body line a `{...}`
/// in quotes is an expression; a literal brace comes from one
/// (`{"{"}`). `LET s="a } b"` is a literal. (Review of ksk-ic5u, 1 and 3.)
#[test]
fn braces_in_quoted_values() {
    let mut extra = String::from(
        "gcode-macro \"SAY\" {\n    param \"T\" type=\"string\" default=\"-\"\n    param \"N\" type=\"string\" default=\"0\"\n    gcode \"ECHO [{T}] {N}\"\n}\n",
    );
    extra += &mac(
        "DDD",
        r#"        LET u={"a{b"}
        SAY T="{u}" N=2"#,
    );
    extra += &mac(
        "EEE",
        r#"        LET u={"x{"}
        LET v={"}y"}
        SAY T="{u}" N="{v}""#,
    );
    extra += &mac(
        "FFF",
        r#"        LET s="a }} b"
        SAY T="{s}" N="{"{"}lit{"}"}""#,
    );
    let cfg = config("quoted-braces", &extra);
    let mut it = Interpreter::default();
    let (out, err, m, sim) = run(
        &cfg,
        &mut it,
        &[
            r#"SAY T="a{b" N=3"#,
            r#"SAY T="x{" N="7}""#,
            "DDD",
            "EEE",
            "FFF",
        ],
    );
    assert_eq!(err, None, "{out:?}");
    assert_eq!(
        out,
        ["[a{b] 3", "[x{] 7}", "[a{b] 2", "[x{] }y", "[a } b] {lit}"]
    );
    down(m, sim);
    assert_eq!(
        parse_line(r#"SET_FAN_SPEED FAN="a{b" SPEED=1"#).unwrap(),
        Some(kiseki_gcode::Command::NamedFan {
            name: "a{b".into(),
            duty: 1.0
        })
    );
    assert!(
        parse_line(r#"SET_FAN_SPEED FAN="a{" SPEED="}1""#)
            .unwrap_err()
            .contains("SPEED")
    );
}

/// Unknown extended words in a file (`SET_PRINT_STATS_INFO`) are skipped
/// with a note whatever their quotes hold, as before quoting existed;
/// stray `)` is dropped on extended lines too; spaces around `=` are
/// named. (Review of ksk-ic5u, 2, 4 and 5.)
#[test]
fn unknown_words_skip_and_quote_errors() {
    for l in [
        r#"SET_PRINT_STATS_INFO NAME="part"#,
        r#"SET_PRINT_STATS_INFO NAME="C:\x""#,
    ] {
        assert!(
            matches!(parse_line(l), Ok(Some(kiseki_gcode::Command::Unknown(_)))),
            "{l}"
        );
    }
    // The object labels are built-ins now; one that does not lex is a
    // note, never an error (exclude object, user decision 2026-12-06).
    for l in [
        r#"EXCLUDE_OBJECT_DEFINE NAME="part"#,
        r#"EXCLUDE_OBJECT_START NAME="C:\x""#,
    ] {
        assert!(
            matches!(
                parse_line(l),
                Ok(Some(kiseki_gcode::Command::Object(
                    kiseki_gcode::objects::ObjectCommand::Malformed(_)
                )))
            ),
            "{l}"
        );
    }
    assert_eq!(
        parse_line("SET_FAN_SPEED FAN=part) SPEED=1").unwrap(),
        parse_line("SET_FAN_SPEED FAN=part SPEED=1").unwrap()
    );
    for l in [
        r#"SET_FAN_SPEED FAN= "part" SPEED=1"#,
        r#"SET_FAN_SPEED FAN ="part" SPEED=1"#,
    ] {
        let e = parse_line(l).unwrap_err();
        assert!(e.contains("no spaces around `=`"), "{l}: {e}");
    }
    let cfg = config(
        "unknown-words",
        "gcode-macro \"SAY\" {\n    param \"T\" type=\"string\" default=\"-\"\n    gcode \"ECHO [{T}]\"\n}\n",
    );
    let mut it = Interpreter::default();
    let (_, _, m, sim) = run(&cfg, &mut it, &[]);
    for l in [r#"SAY T= "x""#, r#"SAY T ="x""#] {
        let e = it.run_line(&m, l, 1).unwrap_err().to_string();
        assert!(e.contains("no spaces around `=`"), "{l}: {e}");
    }
    let r =
        job("EXCLUDE_OBJECT_DEFINE NAME=\"part\nEXCLUDE_OBJECT_START NAME=\"C:\\x\"\nSAY T=done\n")
            .run(&m, |_| {});
    assert_eq!(r.status.state, JobState::Done, "{:?}", r.output);
    assert!(r.output.iter().any(|o| o == "[done]"), "{:?}", r.output);
    down(m, sim);
}

/// `{{` and `}}` are literal braces in body text; a substituted value
/// holding them passes through a nested call as is (never un-doubled).
#[test]
fn brace_escapes_echo_and_nest() {
    let mut extra = String::from(
        "gcode-macro \"SAY\" {\n    param \"T\" type=\"string\" default=\"-\"\n    gcode \"ECHO [{T}]\"\n}\n",
    );
    extra += &mac(
        "LIT",
        r#"        ECHO {{a}} }}{{ {1 + 1}
        LET s="x{{{{y}}}}z"
        SAY T="{s}"
        SAY T="p{{q}}r"
        SAY T={s}"#,
    );
    extra += &mac("RELAY", r#"        SAY T="{T}""#)
        .replace("    gcode", "    param \"T\" type=\"string\"\n    gcode");
    let cfg = config("brace-escapes", &extra);
    let mut it = Interpreter::default();
    let (out, err, m, sim) = run(&cfg, &mut it, &["LIT", r#"RELAY T="a{{b}}c""#]);
    assert_eq!(err, None, "{out:?}");
    assert_eq!(
        out,
        ["{a} }{ 2\n[x{{y}}z]\n[p{q}r]\n[x{{y}}z]", "[a{{b}}c]"]
    );
    down(m, sim);
}

/// A computed command word: a macro-syntax line at load and at run time,
/// whatever it resolves to; a self-call through it is stopped by the
/// depth limit.
#[test]
fn computed_command_words() {
    let mut extra = String::from(
        "gcode-macro \"SAY\" {\n    param \"T\" type=\"string\" default=\"-\"\n    gcode \"ECHO [{T}]\"\n}\n",
    );
    extra += &mac(
        "CMAC",
        "        LET c=\"SAY\"\n        {c} T=\"a;b (c\" ; comment",
    );
    extra += &mac(
        "CEXT",
        r#"        {"SET_FAN_SPEED"} FAN="no;such (fan" SPEED=0.5"#,
    );
    extra += &mac("CCLASSIC", r#"        {"G4"} P="1;x""#);
    extra += &mac(
        "CUNKNOWN",
        r#"        {"SET_PRINT_STATS_INFO"} NAME="a;b"
        ECHO after"#,
    );
    extra += &mac("SELF", "        LET c=\"SELF\"\n        {c}");
    extra += &mac("GN", "        LET n=4\n        G{n} P0\n        ECHO ok");
    let cfg = config("computed-words", &extra);
    let mut it = Interpreter::default();
    let (_, _, m, sim) = run(&cfg, &mut it, &[]);
    let mut line = |l: &str| it.run_line(&m, l, 1).map_err(|e| e.to_string());
    assert_eq!(line("CMAC").unwrap(), Some("[a;b (c]".into()));
    let e = line("CEXT").unwrap_err();
    assert!(e.contains("no;such (fan"), "{e}");
    let e = line("CCLASSIC").unwrap_err();
    println!("classic: {e}");
    assert!(e.contains("P=\"1;x\""), "{e}");
    let o = line("CUNKNOWN").unwrap();
    println!("unknown: {o:?}");
    assert!(o.unwrap_or_default().ends_with("after"));
    let e = line("SELF").unwrap_err();
    assert!(e.contains("nested deeper than 8"), "{e}");
    assert_eq!(line("GN").unwrap(), Some("ok".into()));
    let _ = m.wait_idle();
    down(m, sim);
    // The rule, by itself.
    assert_eq!(
        kiseki_gcode::parse_call(
            "SET_FAN_SPEED",
            &kiseki_config::macros::line::args(r#"FAN="a;b" SPEED=1 ; c"#).unwrap()
        )
        .map(Some)
        .unwrap(),
        Some(kiseki_gcode::Command::NamedFan {
            name: "a;b".into(),
            duty: 1.0
        })
    );
}

/// A computed call and the same call written out give the same result
/// for every value, quoted or not: the value is handed over as a value,
/// never written into a line and read again, so every special character
/// arrives intact (review of ksk-pk44, 1; the structured calls of
/// ksk-cf0f).
#[test]
fn computed_and_literal_calls_agree() {
    let mut extra = String::from(
        "gcode-macro \"SAY\" {\n    param \"T\" type=\"string\" default=\"-\"\n    gcode \"ECHO [{T}]\"\n}\n",
    );
    let p = "    param \"V\" type=\"string\"\n    gcode";
    extra += &mac("LITU", "        SAY T={V}").replace("    gcode", p);
    extra += &mac("LITQ", r#"        SAY T="{V}""#).replace("    gcode", p);
    extra += &mac("COMU", "        LET c=\"SAY\"\n        {c} T={V}").replace("    gcode", p);
    extra += &mac("COMQ", "        LET c=\"SAY\"\n        {c} T=\"{V}\"").replace("    gcode", p);
    // Mixed text and an expression, unquoted: its text.
    extra += &mac("LITM", "        SAY T=<{V}>").replace("    gcode", p);
    extra += &mac("COMM", "        LET c=\"SAY\"\n        {c} T=<{V}>").replace("    gcode", p);
    let cfg = config("computed-equiv", &extra);
    let mut it = Interpreter::default();
    let (_, _, m, sim) = run(&cfg, &mut it, &[]);
    for v in [
        "plain",
        "a;b",
        "a(b",
        "a)b",
        "a*b",
        "a\"b",
        "a\\b",
        "{x}",
        "a}b",
        "a{b",
        "a b",
        "",
        "N=7",
        "a=b",
        " lead",
        "trail ",
        "T=x U=y",
        "\"",
        "\\",
        "a ; b (c) *d",
    ] {
        let q = kiseki_config::macros::line::quote(v);
        let mut call = |mac: &str| {
            it.run_line(&m, &format!("{mac} V={q}"), 1)
                .map_err(|e| e.to_string())
        };
        for mac in ["LITU", "LITQ", "COMU", "COMQ"] {
            assert_eq!(call(mac), Ok(Some(format!("[{v}]"))), "{mac} {v:?}");
        }
        for mac in ["LITM", "COMM"] {
            assert_eq!(call(mac), Ok(Some(format!("[<{v}>]"))), "{mac} {v:?}");
        }
    }
    down(m, sim);
}

/// Quoted values are strings: `LET` templates, string default
/// templates, escapes, a built string through a nested call, and a
/// quoted value for a number parameter refused at run time.
#[test]
fn quoted_templates_and_types() {
    let mut extra = String::from(
        "gcode-macro \"SAY\" {\n    param \"T\" type=\"string\" default=\"-\"\n    param \"N\" type=\"number\" default=0\n    gcode \"ECHO [{T}] {N}\"\n}\n",
    );
    extra += &mac(
        "TPL",
        r#"        LET x=2
        LET s="a {x} b {x + 1} \"q\" \\ {{c}};(d)"
        ECHO {s}
        LET n="{x}"
        ECHO {n == "2"}
        LET f="5"
        ECHO {f == "5"}
        ECHO {W} {D}
        SAY T="{s}" N={x}"#,
    )
    .replace(
        "    gcode",
        "    param \"W\" type=\"string\" default=\"w {1 + 1} {{lit}}\"\n    param \"D\" type=\"string\" default=\" {{ \"\n    gcode",
    );
    let cfg = config("quoted-templates", &extra);
    let mut it = Interpreter::default();
    let (out, err, m, sim) = run(&cfg, &mut it, &["TPL"]);
    assert_eq!(err, None, "{out:?}");
    assert_eq!(
        out,
        ["a 2 b 3 \"q\" \\ {c};(d)\ntrue\ntrue\nw 2 {lit}  { \n[a 2 b 3 \"q\" \\ {c};(d)] 2"]
    );
    let e = it.run_line(&m, r#"SAY N="5""#, 1).unwrap_err().to_string();
    assert!(e.contains("a quoted value is a string"), "{e}");
    assert_eq!(
        it.run_line(&m, "SAY T=5 N=5", 1).unwrap(),
        Some("[5] 5".into())
    );
    down(m, sim);
}

/// `G{n};c`, `G{n}(c)` and `G{n} ;c` are classic lines; a line number
/// before a computed word is dropped; `ECHO{x}` is ECHO; a computed word
/// that renders to `ECHO` echoes (review of
/// ksk-pk44, 2, 4 and 5).
#[test]
fn classic_and_computed_words_at_run_time() {
    let mut extra = String::from(
        "gcode-macro \"SAY\" {\n    param \"T\" type=\"string\" default=\"-\"\n    gcode \"ECHO [{T}]\"\n}\n",
    );
    extra += &mac(
        "KC",
        "        LET n=90\n        G{n};c\n        G{n}(c)\n        G{n} ;c\n        N10 {\"SAY\"} T=1\n        ECHO{n} a=\"b;c",
    );
    extra += &mac("KCTRL", "        LET c=\"ECHO\"\n        {c} hi");
    let cfg = config("classic-computed-run", &extra);
    let mut it = Interpreter::default();
    let (out, err, m, sim) = run(&cfg, &mut it, &["KC"]);
    assert_eq!(err, None, "{out:?}");
    assert_eq!(out, ["[1]\n90 a=\"b"]);
    assert_eq!(it.run_line(&m, "KCTRL", 1).unwrap(), Some("hi".into()));
    down(m, sim);
}

/// A computed line through the print-job path (`job.start {"run": ...}`
/// is [`Job::macro_call`]): the macro call and the extended command it
/// resolves to run as in the console.
#[test]
fn computed_line_in_a_macro_job() {
    let mut extra = String::from(
        "gcode-macro \"SAY\" {\n    param \"T\" type=\"string\" default=\"-\"\n    gcode \"ECHO [{T}]\"\n}\n",
    );
    extra += &mac(
        "CJOB",
        "        LET c=\"SAY\" v=\"x;y (z)\"\n        {c} T=\"{v}\" ; note\n        PROGRESS {1} done",
    );
    let cfg = config("computed-job", &extra);
    let (m, sim) = up(&cfg, 7);
    let r = Job::macro_call("CJOB", JobOptions::default()).run(&m, |_| {});
    assert_eq!(r.status.state, JobState::Done, "{:?}", r.output);
    assert!(r.output.iter().any(|o| o == "[x;y (z)]"), "{:?}", r.output);
    down(m, sim);
}

/// A value that starts a word may not bring its own `KEY=`, and no
/// substituted value may hold a control character (review of
/// ksk-pk44, round 2).
#[test]
fn equals_and_control_characters_in_values() {
    let mut extra = String::from(
        "gcode-macro \"SAY\" {\n    param \"N\" type=\"number\" default=0\n    param \"T\" type=\"string\" default=\"-\"\n    gcode \"ECHO [{T}] {N}\"\n}\n",
    );
    let p = "    param \"V\" type=\"string\"\n    gcode";
    extra += &mac("WORD", "        LET c=\"SAY\"\n        {c} T={V}").replace("    gcode", p);
    extra += &mac("CLASSIC", "        G1 X{V}").replace("    gcode", p);
    extra += &mac("MSG", "        M117 {V}").replace("    gcode", p);
    extra += &mac("EC", "        ECHO {V}").replace("    gcode", p);
    extra += &mac("QUO", "        SAY T=\"{V}\"").replace("    gcode", p);
    let cfg = config("eq-ctl", &extra);
    let mut it = Interpreter::default();
    let (_, _, m, sim) = run(&cfg, &mut it, &[]);
    let mut call = |mac: &str, v: &str| {
        let q = kiseki_config::macros::line::quote(v);
        it.run_line(&m, &format!("{mac} V={q}"), 1)
            .map_err(|e| e.to_string())
    };
    // N=7 is a value: delivered as text, it does not set N.
    assert_eq!(call("WORD", "N=7"), Ok(Some("[N=7] 0".into())));
    // Control characters: refused on every kind of line.
    for mac in ["WORD", "CLASSIC", "MSG", "EC", "QUO"] {
        for v in ["a\nG28", "a\rb", "a\tb", "a\u{1}b"] {
            let e = call(mac, v).unwrap_err();
            assert!(e.contains("control character"), "{mac} {v:?}: {e}");
        }
    }
    // Classic lines otherwise insert text as written.
    assert!(call("MSG", "5 Y7").is_ok());
    down(m, sim);
}

/// A computed word rendering to `ECHO`, `ABORT` or `PROGRESS` works as
/// the written-out word, text as rendered; one rendering to a variable
/// or control-flow word is refused by name.
#[test]
fn computed_echo_abort_progress_and_control_words() {
    let mut extra = String::new();
    extra += &mac(
        "CE",
        "        LET w=\"echo\"\n        {w} hi {{x}} T=\"a b\"",
    );
    extra += &mac("CA", "        LET w=\"ABORT\"\n        {w} stop here");
    extra += &mac(
        "CP",
        "        LET w=\"PROGRESS\"\n        {w} 0.5 half\n        ECHO done",
    );
    for w in ["LET", "IF", "ELSEIF", "ELSE", "WHILE", "END"] {
        extra += &mac(
            &format!("C{}", w.to_ascii_uppercase()),
            &format!("        LET w=\"{w}\"\n        {{w}} x"),
        );
    }
    let cfg = config("computed-echo", &extra);
    let mut it = Interpreter::default();
    let (_, _, m, sim) = run(&cfg, &mut it, &[]);
    let mut line = |l: &str| it.run_line(&m, l, 1).map_err(|e| e.to_string());
    assert_eq!(line("CE").unwrap(), Some("hi {x} T=\"a b\"".into()));
    assert!(line("CA").unwrap_err().contains("ABORT: stop here"));
    assert_eq!(line("CP").unwrap(), Some("done".into()));
    for w in ["LET", "IF", "ELSEIF", "ELSE", "WHILE", "END"] {
        let e = line(&format!("C{w}")).unwrap_err();
        assert!(
            e.contains(&format!("a computed command word cannot be `{w}`")),
            "{w}: {e}"
        );
    }
    down(m, sim);
}

/// A quoted value for a number shows the user's own value without its
/// quotes, for macros and built-in commands alike; a quoted text that is
/// not a number gets a neutral wording.
#[test]
fn quoted_number_messages_show_the_value() {
    let extra = String::from(
        "gcode-macro \"PA\" {\n    param \"START\" type=\"number\" default=0\n    param \"ON\" type=\"bool\" default=#false\n    gcode \"ECHO {START}\"\n}\n",
    );
    let cfg = config("quoted-number-message", &extra);
    let mut it = Interpreter::default();
    let (_, _, m, sim) = run(&cfg, &mut it, &[]);
    let mut line = |l: &str| it.run_line(&m, l, 1).unwrap_err().to_string();
    let e = line(r#"PA START="0""#);
    assert!(e.contains("write it without quotes (`START=0`)"), "{e}");
    let e = line(r#"PA START="-0.25""#);
    assert!(e.contains("(`START=-0.25`)"), "{e}");
    let e = line(r#"PA START="abc""#);
    assert!(e.contains("write the number without quotes"), "{e}");
    let e = line(r#"PA ON="true""#);
    assert!(e.contains("(`ON=true`)"), "{e}");
    let e = line(r#"PA ON="yes""#);
    assert!(e.contains("write the bool without quotes"), "{e}");
    down(m, sim);
    let e = parse_line(r#"SET_PRESSURE_ADVANCE ADVANCE="0.05""#).unwrap_err();
    assert!(e.contains("(`ADVANCE=0.05`)"), "{e}");
    let e = parse_line(r#"SET_FAN_SPEED FAN=part SPEED="half""#).unwrap_err();
    assert!(e.contains("write the number without quotes"), "{e}");
}

/// Review of ksk-cf0f, 1: a `( ... )` comment before the command word
/// (and around a line number) changes nothing, on console, file and
/// batch lines and in bodies, for every kind of word.
#[test]
fn leading_comments_change_nothing() {
    use kiseki_gcode::Command;
    let fan = Some(Command::NamedFan {
        name: "part".into(),
        duty: 1.0,
    });
    for l in [
        "(c) SET_FAN_SPEED FAN=part SPEED=1",
        "N5 (c) SET_FAN_SPEED FAN=part SPEED=1",
        "(a)(b) N5 SET_FAN_SPEED FAN=part SPEED=1",
    ] {
        assert_eq!(parse_line(l), Ok(fan.clone()), "{l}");
    }
    for (l, plain) in [
        ("(c) G1 X1", "G1 X1"),
        ("(c)N5 G1 X1", "G1 X1"),
        ("N5(c)G1 X1", "G1 X1"),
        ("(c) M400", "M400"),
        ("(c) GET_GCODE_OFFSET", "GET_GCODE_OFFSET"),
        ("(c) FOO_BAR X=1", "FOO_BAR X=1"),
        ("(c)", ""),
    ] {
        assert_eq!(parse_line(l), parse_line(plain), "{l}");
    }
    let mut extra = String::from(
        "gcode-macro \"SAY\" {\n    param \"T\" type=\"string\" default=\"-\"\n    gcode \"ECHO [{T}]\"\n}\n",
    );
    extra += &mac(
        "BODY",
        "        (a) SAY T=1\n        N5 (b) {\"SAY\"} T=2\n        (c) IF {true}\n        (d) ECHO three\n        (e) END",
    );
    let cfg = config("leading-comments", &extra);
    let mut it = Interpreter::default();
    let (out, err, m, sim) = run(&cfg, &mut it, &["(note) SAY T=x", "N3 (a) (b) say", "BODY"]);
    assert_eq!(err, None);
    assert_eq!(out, ["[x]", "[-]", "[1]\n[2]\nthree"]);
    down(m, sim);
}

/// Review of ksk-cf0f, 3: a computed line keeps bare words (templates
/// of text and expressions). Free text for `ECHO`/`ABORT`/`PROGRESS` and a
/// classic command, as written (spacing kept); refused for a macro or a
/// built-in. Review 4: a control character in any substituted value is
/// refused on every path.
#[test]
fn computed_lines_take_bare_words() {
    let mut extra = String::from(
        "gcode-macro \"SAY\" {\n    param \"T\" type=\"string\" default=\"-\"\n    gcode \"ECHO [{T}]\"\n}\n\
         gcode-macro \"QUIET\" {\n    param \"T\" type=\"string\" default=\"-\"\n    gcode \"ECHO quiet\"\n}\n",
    );
    extra += &mac(
        "CE",
        "        LET c=\"ECHO\" x=\"w\"\n        {c} hello  {x}   T=\"a \\\" b\" {1 + 1}",
    );
    extra += &mac(
        "CG",
        "        LET c=\"G4\" v=0 w=\"x\"\n        {c} P{v}\n        {c} P{w}",
    );
    extra += &mac(
        "CP",
        "        LET c=\"PROGRESS\" f=0.25\n        {c} {f}  at {c}\n        ECHO done",
    );
    extra += &mac("CA", "        LET c=\"ABORT\" x=\"y\"\n        {c} bye {x}");
    extra += &mac("CM", "        LET c=\"SAY\"\n        {c} {c}");
    extra += &mac(
        "CX",
        "        LET c=\"SET_FAN_SPEED\"\n        {c} FAN=part {c}",
    );
    let p = "    param \"V\" type=\"string\"\n    gcode";
    extra += &mac("TE", "        LET c=\"ECHO\"\n        {c} a{V}").replace("    gcode", p);
    extra += &mac("TG", "        LET c=\"G1\"\n        {c} X{V}").replace("    gcode", p);
    extra += &mac("TM", "        QUIET T={V}").replace("    gcode", p);
    extra += &mac("TQ", "        QUIET T=\"{V}\"").replace("    gcode", p);
    extra += &mac("TF", "        SET_FAN_SPEED FAN={V} SPEED=1").replace("    gcode", p);
    extra += &mac("TC", "        LET c=\"QUIET\"\n        {c} T=a{V}").replace("    gcode", p);
    let cfg = config("computed-bare", &extra);
    let mut it = Interpreter::default();
    let (_, _, m, sim) = run(&cfg, &mut it, &[]);
    let mut line = |l: &str| it.run_line(&m, l, 1).map_err(|e| e.to_string());
    assert_eq!(
        line("CE").unwrap(),
        Some("hello  w   T=\"a \\\" b\" 2".into())
    );
    let e = line("CG").unwrap_err();
    assert!(e.contains("G4 Px"), "{e}");
    assert_eq!(line("CP").unwrap(), Some("done".into()));
    assert!(line("CA").unwrap_err().contains("ABORT: bye y"));
    let e = line("CM").unwrap_err();
    assert!(e.contains("SAY: `SAY` is not KEY=VALUE"), "{e}");
    let e = line("CX").unwrap_err();
    assert!(e.contains("`SET_FAN_SPEED` is not KEY=VALUE"), "{e}");
    assert_eq!(line("TM V=ok").unwrap(), Some("quiet".into()));
    for mac in ["TE", "TG", "TM", "TQ", "TF", "TC"] {
        for v in ["a\nG28", "a\tb", "a\u{1}b"] {
            let q = kiseki_config::macros::line::quote(v);
            let e = line(&format!("{mac} V={q}")).unwrap_err();
            assert!(e.contains("control character"), "{mac} {v:?}: {e}");
        }
    }
    down(m, sim);
}

/// Review of ksk-cf0f, 5 and 7: one quoted-number message, its example
/// itself accepted; a lex error of a built-in names it.
#[test]
fn one_quoted_number_message_and_named_lex_errors() {
    let e = parse_line(r#"SET_FAN_SPEED FAN=part SPEED=" 0.5""#).unwrap_err();
    assert!(e.contains("write the number without quotes"), "{e}");
    assert!(!e.contains("SPEED= 0.5"), "{e}");
    let e = parse_line(r#"SET_FAN_SPEED FAN=part SPEED="0.5""#).unwrap_err();
    assert!(e.contains("(`SPEED=0.5`)"), "{e}");
    assert!(parse_line("SET_FAN_SPEED FAN=part SPEED=0.5").is_ok());
    for l in [
        r#"SET_FAN_SPEED FAN="part SPEED=1"#,
        r#"SET_FAN_SPEED FAN="pa\rt" SPEED=1"#,
        "SET_FAN_SPEED FAN =part SPEED=1",
        r#"SET_FAN_SPEED FAN="part"x SPEED=1"#,
    ] {
        let e = parse_line(l).unwrap_err();
        assert!(e.starts_with("SET_FAN_SPEED: "), "{l}: {e}");
    }
}

// ------------------------------------------------------- heater builtins

fn target_of(m: &Machine, name: &str) -> f64 {
    m.temperatures()
        .into_iter()
        .find(|h| h.name == name)
        .unwrap()
        .target
}

/// The three heater builtins from a macro body, with typed values from
/// expressions, do what the same direct lines do, with no output; a typed
/// string or boolean for a number is the same error as a quoted number on
/// a direct line names (never coerced to its text).
#[test]
fn heater_builtins_from_a_macro_match_direct_lines() {
    let mut extra = mac(
        "HEAT",
        "        LET t=50 h=\"bed\"\n        SET_HEATER_TEMPERATURE HEATER={h} TARGET={t}\n        TEMPERATURE_WAIT HEATER={h} MINIMUM={t - 100} MAXIMUM={t + 150}",
    );
    extra += &mac("OFF", "        TURN_OFF_HEATERS");
    extra += &mac(
        "STR",
        "        LET t=\"50\"\n        SET_HEATER_TEMPERATURE HEATER=bed TARGET={t}",
    );
    extra += &mac(
        "BOOL",
        "        LET t={1 < 2}\n        TEMPERATURE_WAIT HEATER=bed MAXIMUM={t}",
    );
    let cfg = config("heater-builtins", &extra);
    let (m, sim) = up(&cfg, 21);
    let clk = m.clock().clone();
    let mut it = Interpreter::default();
    assert_eq!(it.run_line(&m, "HEAT", 1).unwrap(), None, "no output");
    clk.sleep(Duration::from_millis(500));
    assert_eq!(target_of(&m, "bed"), 50.0);
    assert_eq!(it.run_line(&m, "OFF", 2).unwrap(), None);
    assert_eq!(target_of(&m, "bed"), 0.0, "at once, not queued");
    // The same through direct lines.
    for l in [
        "SET_HEATER_TEMPERATURE HEATER=bed TARGET=50",
        "TEMPERATURE_WAIT HEATER=bed MINIMUM=-50 MAXIMUM=200",
    ] {
        assert_eq!(it.run_line(&m, l, 3).unwrap(), None, "{l}");
    }
    clk.sleep(Duration::from_millis(500));
    assert_eq!(target_of(&m, "bed"), 50.0);
    assert_eq!(it.run_line(&m, "TURN_OFF_HEATERS", 4).unwrap(), None);
    assert_eq!(target_of(&m, "bed"), 0.0);
    let e = it.run_line(&m, "STR", 5).unwrap_err().to_string();
    assert!(
        e.contains("SET_HEATER_TEMPERATURE: TARGET must be a number, got the string `50`"),
        "{e}"
    );
    let e = it.run_line(&m, "BOOL", 6).unwrap_err().to_string();
    assert!(
        e.contains("TEMPERATURE_WAIT: MAXIMUM must be a number"),
        "{e}"
    );
    let e = it
        .run_line(&m, "SET_HEATER_TEMPERATURE HEATER=bed TARGET=\"50\"", 7)
        .unwrap_err()
        .to_string();
    assert!(e.contains("TARGET is a number parameter"), "{e}");
    // Above max-target: refused before anything is queued, never clamped.
    let e = it
        .run_line(&m, "SET_HEATER_TEMPERATURE HEATER=bed TARGET=500", 8)
        .unwrap_err()
        .to_string();
    assert!(e.contains("above max-target"), "{e}");
    clk.sleep(Duration::from_millis(500));
    assert_eq!(target_of(&m, "bed"), 0.0);
    // A wrong-kind name lists only the kind asked for.
    let e = it
        .run_line(&m, "TEMPERATURE_WAIT SENSOR=bed", 9)
        .unwrap_err()
        .to_string();
    assert!(e.contains("no sensor `bed` (sensors: "), "{e}");
    down(m, sim);
}

/// A range wait run by the interpreter (console, batch) is stopped from
/// inside the wait: by the caller's check (the daemon's `machine.abort`
/// mark) and by a machine abort, each within one poll: every heater off,
/// an error, no fault. The abort flag is left for its owner.
#[test]
fn interpreter_range_wait_stops_on_the_check_and_on_abort() {
    let extra = mac("WAITM", "        TEMPERATURE_WAIT HEATER=bed MINIMUM=500");
    let cfg = config("heater-wait-stop", &extra);
    let (m, sim) = up(&cfg, 22);
    let clk = m.clock().clone();
    let mut it = Interpreter::default();
    // The check: raised after a few looks.
    let looks = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
    let l2 = looks.clone();
    it.macro_check = Some(kiseki_gcode::MacroCheck(std::sync::Arc::new(move || {
        if l2.fetch_add(1, std::sync::atomic::Ordering::SeqCst) >= 20 {
            Err("aborted (machine.abort)".into())
        } else {
            Ok(())
        }
    })));
    for line in ["TEMPERATURE_WAIT HEATER=bed MINIMUM=500", "WAITM"] {
        looks.store(0, std::sync::atomic::Ordering::SeqCst);
        m.set_temperature("hotend", 100.0).unwrap();
        let t0 = clk.now();
        let e = it.run_line(&m, line, 1).unwrap_err().to_string();
        let took = clk.elapsed(t0);
        assert!(
            e.contains(
                "wait for heater `bed` stopped (aborted (machine.abort)); every heater turned off"
            ),
            "{line}: {e}"
        );
        assert!(
            took < Duration::from_secs(3),
            "{line}: inside the wait: {took:?}"
        );
        assert_eq!(target_of(&m, "hotend"), 0.0);
        assert_eq!(m.state(), State::Ready);
    }
    it.macro_check = None;
    // A machine abort from another thread.
    m.set_temperature("hotend", 100.0).unwrap();
    let (r, dt) = std::thread::scope(|sc| {
        let h = clk
            .spawn_scoped(sc, "wait", || {
                let mut it = Interpreter::default();
                it.run_line(&m, "TEMPERATURE_WAIT HEATER=bed MINIMUM=500", 1)
                    .map_err(|e| e.to_string())
            })
            .unwrap();
        clk.sleep(Duration::from_secs(1));
        let t0 = clk.now();
        m.abort();
        let r = h.join().unwrap();
        (r, clk.elapsed(t0))
    });
    let e = r.unwrap_err().to_string();
    assert!(
        e.contains("wait for heater `bed` aborted; every heater turned off"),
        "{e}"
    );
    assert!(dt <= Duration::from_millis(150), "{dt:?}");
    assert_eq!(target_of(&m, "hotend"), 0.0);
    assert_eq!(m.state(), State::Ready);
    assert!(!m.abort_raised(), "consumed by the wait it ended");
    down(m, sim);
}

/// OM1b without the daemon (`kiseki-gcode` alone, as `ks-device`
/// uses it): the fields this crate reads itself work, a field of the
/// daemon's object model is a run-time error saying so, and with a source
/// (`Interpreter::object_source`) it reads the source's object; an
/// extension's value is resolved at evaluation (none is running).
#[test]
fn object_fields_without_and_with_a_source() {
    use kiseki_api::objects::{FanObj, Object};
    use kiseki_gcode::macros::{ObjectSource, ObjectSourceRef};
    let extra = mac(
        "OWN",
        "        ECHO {printer.toolheads.t0.homed.x} {printer.toolhead.filament_diameter} {printer.machine.state}",
    ) + &mac("DAEMON", "        ECHO {printer.daemon.summary}")
        + &mac(
            "FORCED",
            "        ECHO {printer.fans.part.forced} {printer.fans.part.duty}",
        )
        + &mac("EXT", "        ECHO {printer.ext.timelapse.frames}");
    let cfg = config("om1b-source", &extra);
    let mut it = Interpreter::default();
    let (out, err, m, sim) = run(&cfg, &mut it, &["OWN"]);
    assert_eq!(err, None);
    assert_eq!(out, ["false 1.75 ready"]);
    let e = it.run_line(&m, "DAEMON", 2).unwrap_err().to_string();
    assert!(
        e.contains("printer.daemon.summary: this field is read through the daemon's object model"),
        "{e}"
    );
    let e = it.run_line(&m, "EXT", 3).unwrap_err().to_string();
    assert!(
        e.contains("printer.ext.timelapse.frames: no extension `timelapse` is running"),
        "{e}"
    );
    // A source: its object, read now; the fields this crate reads itself
    // still come from the machine (`duty`, the duty the fan actually runs
    // at: 0 here, not the source's 0.5).
    struct Src;
    impl ObjectSource for Src {
        fn object(&self, _: &kiseki_machine::Machine, id: &str) -> Option<Object> {
            (id == "fans.part").then_some(Object::Fan(FanObj {
                duty: Some(0.5),
                set_duty: Some(0.5),
                heater: None,
                forced: Some(true),
                rule: None,
            }))
        }
    }
    it.object_source = Some(ObjectSourceRef(std::sync::Arc::new(Src)));
    assert_eq!(
        it.run_line(&m, "FORCED", 4).unwrap().as_deref(),
        Some("true 0")
    );
    let e = it.run_line(&m, "DAEMON", 5).unwrap_err().to_string();
    assert!(
        e.contains("printer.daemon.summary: no object `daemon` now"),
        "{e}"
    );
    down(m, sim);
}

/// A plugin's command through a computed word fails "not running" at run
/// time (no extension host yet), and `printer.ext.<plugin>.<field>` is
/// read as the manifest's type: a mismatch is an error, a string field
/// takes any value's text.
#[test]
fn plugin_commands_and_typed_ext_fields_at_run_time() {
    use kiseki_api::objects::{FanObj, Object};
    use kiseki_gcode::macros::{ObjectSource, ObjectSourceRef};
    let pdir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("gcode-macros-plugin-files");
    let _ = std::fs::remove_dir_all(&pdir);
    std::fs::create_dir_all(&pdir).unwrap();
    std::fs::write(
        pdir.join("plugin.kdl"),
        "plugin \"tune\" version=\"1\" api=0 license=\"MIT\"\nextension exec=\"x\"\ncommand \"TUNE_RESET\"\nobject {\n    field \"duty\" type=\"bool\"\n    field \"forced\" type=\"bool\"\n    field \"set_duty\" type=\"string\"\n}\n",
    )
    .unwrap();
    let mut extra = format!("plugin \"tune\" path=\"{}\"\n", pdir.display());
    extra += &mac("COMPUTED", r#"        {"TUNE_RESET"}"#);
    extra += &mac("MISMATCH", "        ECHO {printer.ext.tune.duty}");
    extra += &mac(
        "BOOL",
        "        IF {printer.ext.tune.forced}\n          ECHO yes\n        END",
    );
    extra += &mac("TEXT", "        ECHO {printer.ext.tune.set_duty}");
    let cfg = config("plugin-run", &extra);
    let mut it = Interpreter::default();
    let (_, _, m, sim) = run(&cfg, &mut it, &[]);
    let e = it.run_line(&m, "COMPUTED", 1).unwrap_err().to_string();
    assert!(e.contains("plugin tune is not running"), "{e}");
    struct Src;
    impl ObjectSource for Src {
        fn object(&self, _: &kiseki_machine::Machine, id: &str) -> Option<Object> {
            // A fan object stands in for the extension's: `duty` is a
            // number, `forced` a bool, `set_duty` a number.
            (id == "ext.tune").then_some(Object::Fan(FanObj {
                duty: Some(0.5),
                set_duty: Some(0.25),
                heater: None,
                forced: Some(true),
                rule: None,
            }))
        }
    }
    it.object_source = Some(ObjectSourceRef(std::sync::Arc::new(Src)));
    let e = it.run_line(&m, "MISMATCH", 2).unwrap_err().to_string();
    assert!(
        e.contains("the plugin's manifest makes it a bool, the extension gave a number"),
        "{e}"
    );
    assert_eq!(it.run_line(&m, "BOOL", 3).unwrap().as_deref(), Some("yes"));
    assert_eq!(it.run_line(&m, "TEXT", 4).unwrap().as_deref(), Some("0.25"));
    let _ = m.wait_idle();
    down(m, sim);
}

/// A heater-linked fan reads the duty it runs at: 0 while its heater is
/// cold, 1 once the heater holds it on (its set duty stays 0).
#[test]
fn a_held_fan_reads_the_duty_it_runs_at() {
    let extra = mac("HF", "        ECHO {printer.fans[\"hotend-fan\"].duty}");
    let cfg = config("held-fan", &extra);
    let mut it = Interpreter::default();
    let (out, err, m, sim) = run(&cfg, &mut it, &["HF", "M109 S200", "HF"]);
    assert_eq!(err, None);
    let f = m
        .fans()
        .into_iter()
        .find(|f| f.name == "hotend-fan")
        .unwrap();
    assert!(f.forced);
    assert_eq!(f.duty, 0.0);
    assert_eq!(f.heater.as_deref(), Some("hotend"));
    assert_eq!(out, ["0", "1"]);
    down(m, sim);
}

/// `printer.factors.*` reads the interpreter's cell: an `M220`/`M221`
/// earlier in the same macro is seen at once (K-685).
#[test]
fn a_macro_reads_the_factors_cell() {
    let extra = mac(
        "FACT",
        "        ECHO s {printer.factors.speed}\n        M220 S70\n        M221 S105\n        ECHO s {printer.factors.speed} f {printer.factors.flow}",
    );
    let cfg = config("factors", &extra);
    let mut it = Interpreter::default();
    let (out, err, m, sim) = run(&cfg, &mut it, &["FACT"]);
    assert_eq!(err, None);
    assert_eq!(out.join("\n"), "s 100\ns 70 f 105");
    down(m, sim);
}

/// A toolhead's macro names follow its tool number: a toolhead `left`
/// numbered 2 is `printer.toolheads.t2` and the view `printer.toolhead`;
/// its name, its extruder's diameters and the homed flags read from it
/// (without the daemon's object model).
#[test]
fn toolhead_names_follow_the_tool_number() {
    let extra = "remove toolhead \"t0\"\n\
        toolhead \"left\" tool=2 {\n\
            heater \"hotend\"\n\
            part-fan \"part\"\n\
            extruder { stepper \"extruder\"; nozzle-diameter 0.6; min-extrude-temp 170; }\n\
        }\n"
    .to_string()
        + &mac(
            "TH",
            "        ECHO {printer.toolhead.name} {printer.toolheads.t2.name} {printer.toolheads.t2.nozzle_diameter} {printer.toolheads.t2.homed.x} {printer.toolheads.t2.homed.all}",
        );
    let cfg = config("toolhead-t2", &extra);
    let mut it = Interpreter::default();
    let (out, err, m, sim) = run(&cfg, &mut it, &["TH"]);
    assert_eq!(err, None);
    assert_eq!(out, ["left left 0.6 false false"]);
    down(m, sim);
}

/// Built-in commands and macros overridden with `rename-previous=`: from a
/// file line or a macro, in any spelling, their arguments handed on.
fn overrides() -> String {
    let over = |name: &str, new: &str, params: &str, body: &str| {
        format!(
            "gcode-macro \"{name}\" rename-previous=\"{new}\" {{\n{params}\n    gcode #\"\"\"\n{body}\n        \"\"\"#\n}}\n"
        )
    };
    [
        over(
            "G28",
            "G28_BASE",
            "",
            "        ECHO home [{args}]\n        G28_BASE {args}\n        ECHO homed {printer.toolhead.homed.x} {printer.toolhead.homed.z}",
        ),
        over(
            "M104",
            "M104_BASE",
            "    param \"S\" type=\"number\" default=0",
            "        m104_base {args} S{S + 5}",
        ),
        // A second wrap of a built-in command.
        over("M104", "M104_2", "", "        ECHO second\n        M104_2 {args}"),
        over(
            "SET_HEATER_TEMPERATURE",
            "HEAT_BASE",
            "",
            "        HEAT_BASE {args} TARGET=40",
        ),
        mac("SAY", "        ECHO base"),
        "gcode-macro \"SAY\" {\n    param \"T\" type=\"string\"\n    param \"N\" type=\"number\" default=1\n    gcode #\"\"\"\n        ECHO say {T} {N}\n        \"\"\"#\n}\n".to_string(),
        over(
            "SAY",
            "SAY_1",
            "    param \"LOUD\" type=\"bool\" default=#false",
            "        ECHO loud {LOUD} {N}\n        SAY_1 {args}",
        ),
        mac("COOL", "        SET_HEATER_TEMPERATURE HEATER=hotend TARGET=0"),
        mac("CALLS", "        G28 X\n        LET c=\"G28\"\n        {c} Y\n        {c}_BASE Z"),
    ]
    .concat()
}

#[test]
fn an_overridden_command_runs_the_macro_and_the_new_name_the_command() {
    let cfg = config("override", &overrides());
    let (m, sim) = up(&cfg, 7);
    let mut it = Interpreter::default();
    let mut line = |l: &str| {
        let r = it.run_line(&m, l, 1);
        r.map(Option::unwrap_or_default).map_err(|e| e.to_string())
    };
    assert_eq!(line("G28_BASE X").unwrap(), "");
    assert_eq!(line("G28 X Y").unwrap(), "home [X Y]\nhomed true false");
    assert_eq!(line("N3 g028 ; all").unwrap(), "home []\nhomed true true");
    assert_eq!(
        line("CALLS").unwrap(),
        "home [X]\nhomed true true\nhome [Y]\nhomed true true"
    );
    let target = |name: &str| {
        let t = m.temperatures();
        t.iter().find(|h| h.name == name).map(|h| h.target)
    };
    assert_eq!(line("M104 S50").unwrap(), "second");
    m.wait_idle().unwrap();
    assert_eq!(target("hotend"), Some(55.0));
    line("M104_BASE S45").unwrap();
    m.wait_idle().unwrap();
    assert_eq!(target("hotend"), Some(45.0));
    // What the line writes out replaces the same argument of `{args}`.
    line("SET_HEATER_TEMPERATURE HEATER=hotend TARGET=60").unwrap();
    m.wait_idle().unwrap();
    assert_eq!(target("hotend"), Some(40.0));
    line("heat_base HEATER=hotend TARGET=0").unwrap();
    m.wait_idle().unwrap();
    assert_eq!(target("hotend"), Some(0.0));
    // A macro may call an override that takes any argument.
    line("COOL").unwrap();
    m.wait_idle().unwrap();
    assert_eq!(target("hotend"), Some(40.0));
    // The built-in command checks what it is handed.
    let e = line("G28 Q1").unwrap_err();
    assert!(
        e.contains("G28 (") && e.contains("unsupported word `Q`"),
        "{e}"
    );
    // A macro's parameters, with their checks and as values.
    assert_eq!(
        line("SAY T=\"a \\\"b; c\" LOUD=true N=2").unwrap(),
        "loud true 2\nsay a \"b; c 2"
    );
    let e = line("SAY").unwrap_err();
    assert!(e.contains("T is required"), "{e}");
    let e = line("SAY T=1 Q=1").unwrap_err();
    assert!(e.contains("unknown parameter `Q`"), "{e}");
    down(m, sim);
}

/// The lines of a print file go to the overriding macros too.
#[test]
fn a_print_file_calls_the_overriding_macro() {
    let show = mac(
        "SHOW",
        "        ECHO target {printer.heaters.hotend.target}",
    );
    let cfg = config("override-job", &(overrides() + &show));
    let (m, sim) = up(&cfg, 7);
    let file = Path::new(env!("CARGO_TARGET_TMPDIR")).join("gcode-macros-override-job/p.gcode");
    std::fs::write(
        &file,
        "G28\nM104 S50\nM400\nSHOW\nM104_BASE S45\nM400\nSHOW\nG28_BASE X\n",
    )
    .unwrap();
    let r = Job::open(&file, JobOptions::default())
        .unwrap()
        .run(&m, |_| {});
    assert_eq!(r.status.state, JobState::Done, "{:?}", r.status);
    let out = r.output.join("\n");
    assert!(out.contains("home []") && out.contains("second"), "{out}");
    assert!(
        out.contains("target 55") && out.contains("target 45"),
        "{out}"
    );
    down(m, sim);
}
