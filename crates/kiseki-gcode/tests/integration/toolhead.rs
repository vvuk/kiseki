// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The toolhead in G-code, on the simulated Ender 3 in virtual time:
//! `T0` selects the one toolhead and moves nothing, any other tool is
//! refused (on the console and in a job, which it stops); `M104`/`M109`
//! `T<n>` address tool n's heater; the cold-extrusion guard reads the
//! active toolhead's heater at queue and at commit time; pressure advance
//! is the active toolhead's. Also: `M140`/`M190` ignore `T`, a toolhead
//! answers to its `tool=` number, the unknown-command policy and `T<n>`,
//! and heater commands with `T` typed during a print.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_gcode::job::{InjectError, Job, JobHandle, JobOptions, JobState, JobStatus};
use kiseki_gcode::testprint::{Heat, TestPrint, generate};
use kiseki_gcode::{Interpreter, UnknownPolicy};
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::{Machine, MachineOptions, State};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The refusal of tool 1 on the fixture.
const NO_T1: &str =
    "tool 1 is not configured (configured: T0 (toolhead `t0`); a toolhead's number is its `tool=`)";

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn load(p: &Path) -> PrinterConfig {
    kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            p,
            &LoadOptions {
                board_dirs: vec![root().join("configs/boards")],
                ..Default::default()
            },
        )
        .unwrap(),
    )
}

fn fixture() -> PathBuf {
    root().join("configs/printers/ender3-skr-mini-test-fixture.kdl")
}

/// The fixture, its text changed by `edit`, written under `name` (one
/// name per test: tests run in parallel).
fn config_with(name: &str, edit: impl FnOnce(String) -> String) -> PrinterConfig {
    let text = std::fs::read_to_string(fixture()).unwrap();
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("p.kdl");
    std::fs::write(&p, edit(text)).unwrap();
    load(&p)
}

fn config() -> PrinterConfig {
    load(&fixture())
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

fn lines(m: &Machine, it: &mut Interpreter, ls: &[&str]) {
    for (i, l) in ls.iter().enumerate() {
        it.run_line(m, l, i + 1).unwrap();
    }
}

fn target_of(m: &Machine, name: &str) -> f64 {
    m.temperatures()
        .into_iter()
        .find(|h| h.name == name)
        .unwrap()
        .target
}

/// Extruder motor position, mm.
fn e_mm(m: &Machine, sim: &SimPrinter) -> f64 {
    let xs = m.config().extruder().unwrap().steppers[0];
    sim.motor_steps()[xs] as f64 / m.config().steppers[xs].steps_per_mm()
}

fn job(text: &str) -> Job {
    Job::from_text(
        "test.gcode",
        text.to_string(),
        JobOptions {
            status_interval: Duration::from_millis(100),
            ..JobOptions::default()
        },
    )
}

/// `T0` names the one toolhead, which is active: accepted with no output
/// and no motion, also under the strictest unknown-command policy (it is
/// a known command). `T1` is refused naming the tools that exist; the
/// machine stays Ready.
#[test]
fn t0_is_accepted_and_moves_nothing_other_tools_are_refused() {
    let cfg = config();
    let (m, sim) = up(&cfg, 41);
    assert_eq!(m.active_toolhead().map(|t| t.name.as_str()), Some("t0"));
    let mut it = Interpreter {
        unknown: UnknownPolicy::Error,
        ..Interpreter::default()
    };
    lines(&m, &mut it, &["G28", "G1 Z5 F600"]);
    m.wait_idle().unwrap();
    let (steps, pose) = (sim.motor_steps(), m.queued_pose().unwrap());
    assert_eq!(it.run_line(&m, "T0", 1).unwrap(), None);
    m.wait_idle().unwrap();
    assert_eq!(sim.motor_steps(), steps);
    assert_eq!(m.queued_pose().unwrap(), pose);
    let e = it.run_line(&m, "T1", 2).unwrap_err().to_string();
    assert!(e.contains(NO_T1), "{e}");
    let e = it.run_line(&m, "T7", 3).unwrap_err().to_string();
    assert!(e.contains("tool 7 is not configured"), "{e}");
    assert_eq!(m.state(), State::Ready);
    assert_eq!(sim.motor_steps(), steps);
    down(m, sim);
}

/// In a job, `T0` (slicers write it in their start G-code) runs on; `T1`
/// stops the job at its line, as any refused command does: Failed, motion
/// stopped, the lines after it never run, the machine Ready.
#[test]
fn t0_in_a_job_runs_and_t1_stops_it() {
    let cfg = config();
    let (m, sim) = up(&cfg, 42);
    let r = job("G28\nT0\nG1 Z5 F600\nG1 X20 F6000\n").run(&m, |_| {});
    assert_eq!(r.status.state, JobState::Done, "{:?}", r.output);
    let r = job("G28\nT0\nG1 Z5 F600\nT1\nG1 X50 F6000\n").run(&m, |_| {});
    let JobState::Failed(why) = &r.status.state else {
        panic!("{}", r.status.state)
    };
    assert!(why.contains("line 4"), "{why}");
    assert!(why.contains(NO_T1), "{why}");
    assert_eq!(r.exit_code(), 1);
    assert_eq!(m.state(), State::Ready);
    let x = m.queued_pose().unwrap()[0];
    assert!((x - 50.0).abs() > 1.0, "the line after T1 ran: X {x}");
    down(m, sim);
}

/// `M104`/`M109 T<n>` address tool n's heater; a tool that does not exist
/// is refused naming the tools and changes no target. `M140`/`M190`
/// ignore `T`: the bed has no tool.
#[test]
fn m104_and_m109_address_the_tool_by_number() {
    let cfg = config();
    let (m, sim) = up(&cfg, 43);
    let mut it = Interpreter::default();
    lines(&m, &mut it, &["M104 T0 S150"]);
    m.wait_idle().unwrap();
    assert_eq!(target_of(&m, "hotend"), 150.0);
    for l in ["M104 T1 S210", "M109 T1 S210", "M109 T1 R210"] {
        let e = it.run_line(&m, l, 2).unwrap_err().to_string();
        assert!(e.contains(NO_T1), "{l}: {e}");
    }
    m.wait_idle().unwrap();
    assert_eq!(target_of(&m, "hotend"), 150.0);
    lines(&m, &mut it, &["M109 T0 S160"]);
    assert_eq!(target_of(&m, "hotend"), 160.0);
    let t = m
        .temperatures()
        .into_iter()
        .find(|h| h.name == "hotend")
        .unwrap()
        .temp
        .unwrap();
    assert!(t > 155.0, "M109 T0 waited: {t}");
    lines(&m, &mut it, &["M140 T1 S60"]);
    m.wait_idle().unwrap();
    assert_eq!(target_of(&m, "bed"), 60.0);
    lines(&m, &mut it, &["M140 T0 S50"]);
    m.wait_idle().unwrap();
    assert_eq!(target_of(&m, "bed"), 50.0);
    assert_eq!(target_of(&m, "hotend"), 160.0);
    lines(&m, &mut it, &["M104 T0 S0", "M140 S0"]);
    down(m, sim);
}

/// The fixture with the toolhead's heater named `nozzle` and the bed
/// heater named `hotend`, minimum 60 °C: the guard must read the active
/// toolhead's heater, not one by name.
fn renamed(name: &str) -> PrinterConfig {
    let cfg = config_with(name, |t| {
        t.replace("heater \"hotend\"", "heater \"nozzle\"")
            .replace(
                "heater \"bed\" output=\"main:HB\" sensor=\"main:THB\" {\n",
                "heater \"hotend\" output=\"main:HB\" sensor=\"main:THB\" {\n    kind \"bed\"\n",
            )
            .replace("min-extrude-temp 170", "min-extrude-temp 60")
    });
    assert_eq!(cfg.tool_heater(), Some("nozzle"));
    cfg
}

/// At queue time: after `M104 T0 S0` at rest the active toolhead's heater
/// `nozzle` is still hot but its target is 0, so a feed is refused when
/// queued (no fault), although the heater named `hotend` is hot and on.
#[test]
fn cold_extrusion_at_queue_reads_the_active_toolheads_heater() {
    let cfg = renamed("gtoolhead-queue");
    let (m, sim) = up(&cfg, 44);
    let mut it = Interpreter::default();
    lines(
        &m,
        &mut it,
        &[
            "G28",
            "G1 Z5 F600",
            "M190 S80",
            "M109 T0 S70",
            "M83",
            "M104 T0 S0",
            "M400",
        ],
    );
    let e0 = e_mm(&m, &sim);
    let msg = it.run_line(&m, "G1 E5 F300", 1).unwrap_err().to_string();
    assert!(msg.contains("extrusion refused"), "{msg}");
    assert!(msg.contains("heater `nozzle` target is 0 °C"), "{msg}");
    m.wait_idle().unwrap();
    assert_eq!(m.state(), State::Ready);
    assert_eq!(e_mm(&m, &sim), e0);
    lines(&m, &mut it, &["M140 S0"]);
    down(m, sim);
}

/// At commit time: `M104 T0 S0` queued between two feeds turns the
/// active toolhead's heater down at its print time; the second feed's
/// pieces still to commit then stop with the cold-extrusion fault naming
/// that heater, although the heater named `hotend` stays hot.
#[test]
fn cold_extrusion_at_commit_reads_the_active_toolheads_heater() {
    let cfg = renamed("gtoolhead-commit");
    let (m, sim) = up(&cfg, 45);
    let mut it = Interpreter::default();
    lines(
        &m,
        &mut it,
        &["G28", "G1 Z5 F600", "M190 S80", "M109 T0 S70", "M83"],
    );
    let e0 = e_mm(&m, &sim);
    let r = ["G1 E3 F300", "M104 T0 S0", "G1 E20 F60"]
        .iter()
        .enumerate()
        .try_for_each(|(i, l)| {
            it.run_line(&m, l, i + 1)
                .map(|_| ())
                .map_err(|e| e.to_string())
        })
        .and_then(|_| m.wait_idle().map_err(|e| e.to_string()));
    let msg = r.unwrap_err();
    assert!(msg.contains("cold extrusion"), "{msg}");
    assert!(msg.contains("nozzle"), "{msg}");
    assert!(matches!(m.state(), State::Faulted(_)), "{}", m.state());
    let fed = e_mm(&m, &sim) - e0;
    assert!(fed < 3.0 + 1.6, "fed {fed} mm");
    down(m, sim);
}

/// `SET_PRESSURE_ADVANCE` sets the active toolhead's pressure advance:
/// its extruder state and the setting in force change together, and the
/// report names the toolhead.
#[test]
fn pressure_advance_is_the_active_toolheads() {
    let cfg = config();
    let (m, sim) = up(&cfg, 46);
    let mut it = Interpreter::default();
    assert_eq!(m.extruder_state(0).unwrap().pressure_advance, 0.0);
    let out = it
        .run_line(&m, "SET_PRESSURE_ADVANCE ADVANCE=0.05", 1)
        .unwrap()
        .unwrap();
    assert!(out.contains("pressure advance 0.05 s"), "{out}");
    assert!(out.contains("of toolhead `t0`"), "{out}");
    assert_eq!(m.extruder_state(0).unwrap().pressure_advance, 0.05);
    assert_eq!(m.shaping().advance, 0.05);
    it.run_line(&m, "M900 K0", 2).unwrap();
    assert_eq!(m.extruder_state(0).unwrap().pressure_advance, 0.0);
    assert_eq!(m.extruder_state(1), None);
    down(m, sim);
}

/// `M140`/`M190` accept `T` and ignore it, any number, also when the
/// config has no toolhead (the bed has no tool), as before toolheads.
/// `M104 T0` there is refused: no tool exists.
#[test]
fn bed_commands_ignore_t_also_without_a_toolhead() {
    let mut cfg = config();
    cfg.toolheads.clear();
    let (m, sim) = up(&cfg, 47);
    let mut it = Interpreter::default();
    lines(&m, &mut it, &["M140 S50 T0", "M400"]);
    assert_eq!(target_of(&m, "bed"), 50.0);
    lines(&m, &mut it, &["M140 S45 T3", "M400"]);
    assert_eq!(target_of(&m, "bed"), 45.0);
    lines(&m, &mut it, &["M190 S30 T7"]);
    assert_eq!(target_of(&m, "bed"), 30.0);
    let e = it.run_line(&m, "M104 S100 T0", 1).unwrap_err().to_string();
    assert!(
        e.contains("tool 0 is not configured (the config has no toolhead)"),
        "{e}"
    );
    let e = it.run_line(&m, "T0", 2).unwrap_err().to_string();
    assert!(e.contains("the config has no toolhead"), "{e}");
    lines(&m, &mut it, &["M140 S0"]);
    down(m, sim);
}

/// One toolhead with `tool=2`: its number is what `tool=` says. `T2` and
/// `M104 T2` address it, `M104` without `T` too; `T0` and `M104 T0` are
/// refused naming the configured tool and its `tool=`, and change no
/// target.
#[test]
fn a_single_toolhead_answers_to_its_tool_number() {
    let cfg = config_with("gtoolhead-tool2", |t| {
        t.replace("toolhead \"t0\" {", "toolhead \"left\" tool=2 {")
    });
    assert_eq!(cfg.toolheads[0].tool, 2);
    let (m, sim) = up(&cfg, 48);
    let mut it = Interpreter {
        unknown: UnknownPolicy::Error,
        ..Interpreter::default()
    };
    lines(&m, &mut it, &["M104 S150", "M400"]);
    assert_eq!(target_of(&m, "hotend"), 150.0);
    const NO_T0: &str = "tool 0 is not configured (configured: T2 (toolhead `left`); a toolhead's number is its `tool=`)";
    for l in ["T0", "M104 S160 T0", "M109 S160 T0"] {
        let e = it.run_line(&m, l, 1).unwrap_err().to_string();
        assert!(e.contains(NO_T0), "{l}: {e}");
    }
    m.wait_idle().unwrap();
    assert_eq!(target_of(&m, "hotend"), 150.0);
    assert_eq!(it.run_line(&m, "T2", 2).unwrap(), None);
    lines(&m, &mut it, &["M104 S170 T2", "M400"]);
    assert_eq!(target_of(&m, "hotend"), 170.0);
    lines(&m, &mut it, &["M104 S0"]);
    down(m, sim);
}

/// `T<n>` is a known command: `--unknown warn` does not skip a tool that
/// is not configured (it stops the job), but a tool named in `ignore=`
/// is skipped as asked.
#[test]
fn the_unknown_policy_skips_a_tool_only_when_listed() {
    let cfg = config();
    let (m, sim) = up(&cfg, 49);
    let mut warn = Interpreter {
        unknown: UnknownPolicy::Warn,
        ..Interpreter::default()
    };
    let e = warn.run_line(&m, "T1", 1).unwrap_err().to_string();
    assert!(e.contains(NO_T1), "{e}");
    let mut ignore = Interpreter {
        unknown: UnknownPolicy::parse("ignore=M486,t1").unwrap(),
        ..Interpreter::default()
    };
    assert_eq!(ignore.run_line(&m, "T1", 1).unwrap(), None);
    assert_eq!(ignore.run_line(&m, "T0", 2).unwrap(), None);
    let e = ignore.run_line(&m, "T2", 3).unwrap_err().to_string();
    assert!(e.contains("tool 2 is not configured"), "{e}");
    let text = "G28\nT0\nT1\nG1 Z5 F600\n";
    let with = |unknown: UnknownPolicy| {
        Job::from_text(
            "test.gcode",
            text.to_string(),
            JobOptions {
                status_interval: Duration::from_millis(100),
                unknown,
                ..JobOptions::default()
            },
        )
    };
    let r = with(UnknownPolicy::Warn).run(&m, |_| {});
    let JobState::Failed(why) = &r.status.state else {
        panic!("{}", r.status.state)
    };
    assert!(why.contains("line 3") && why.contains(NO_T1), "{why}");
    let r = with(UnknownPolicy::parse("ignore=T1").unwrap()).run(&m, |_| {});
    assert_eq!(r.status.state, JobState::Done, "{:?}", r.output);
    down(m, sim);
}

type Answers = Arc<Mutex<Vec<(String, Result<Vec<String>, InjectError>)>>>;

fn give(h: &JobHandle, a: &Answers, line: &str) {
    let (a, l) = (a.clone(), line.to_string());
    h.inject(line, Box::new(move |r| a.lock().unwrap().push((l, r))));
}

/// Typed on the console during a print: `M104 S0 T1` (and `M140 T1`'s
/// bed, which ignores `T`) — a tool that does not exist is refused and
/// changes no target; `M104 T0` below the extrusion minimum is refused,
/// at a printing temperature set; `T0`/`T1` and `M109` are outside the
/// console allow-list. The job runs to its end.
#[test]
fn console_heater_commands_with_t_during_a_print() {
    let cfg = config();
    let (m, sim) = up(&cfg, 50);
    let text: String = generate(&TestPrint {
        layers: 3,
        centre: [110.0, 110.0],
        radius: 8.0,
        chord: 0.4,
        heat: Some(Heat {
            bed: 60.0,
            hotend: 205.0,
        }),
    })
    .lines()
    .filter(|l| *l != "M84")
    .map(|l| format!("{l}\n"))
    .collect();
    let half = text.lines().count() / 2;
    let j = job(&text);
    let h = j.handle();
    let a: Answers = Arc::default();
    let given = [
        "M104 S0 T1",
        "M104 S100 T0",
        "M104 S215 T0",
        "T0",
        "T1",
        "M140 S55 T1",
        "M109 S200 T0",
    ];
    let (mut step, mut targets) = (0, None);
    let r = j.run(&m, |s: &JobStatus| {
        if step == 0 && s.state == JobState::Running && s.read.lines > half {
            step = 1;
            for l in given {
                give(&h, &a, l);
            }
        } else if step == 1 && a.lock().unwrap().len() == given.len() {
            step = 2;
            targets = Some((target_of(&m, "hotend"), target_of(&m, "bed")));
        }
    });
    assert_eq!(r.status.state, JobState::Done, "{:?}", r.output);
    let a = a.lock().unwrap();
    let answer = |l: &str| &a.iter().find(|(x, _)| x == l).unwrap().1;
    match answer("M104 S0 T1") {
        Err(InjectError::Failed(e)) => assert!(e.contains(NO_T1), "{e}"),
        r => panic!("M104 S0 T1: {r:?}"),
    }
    match answer("M104 S100 T0") {
        Err(InjectError::Refused(e)) => assert!(e.contains("extrusion minimum"), "{e}"),
        r => panic!("M104 S100 T0: {r:?}"),
    }
    assert!(answer("M104 S215 T0").is_ok());
    assert!(answer("M140 S55 T1").is_ok());
    for l in ["T0", "T1", "M109 S200 T0"] {
        assert!(
            matches!(answer(l), Err(InjectError::Refused(_))),
            "{l}: {:?}",
            answer(l)
        );
    }
    // After the answers: the hotend at the one target set, the bed at
    // the one `M140 T1` set (the bed ignores `T`).
    assert_eq!(targets, Some((215.0, 55.0)));
    down(m, sim);
}
