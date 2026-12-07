// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Resonance slice 1a on the simulated Ender 3 (virtual time): a job
//! gives back the input shapers in force at its start on every end (done,
//! cancel, abort, emergency stop, fault; user decision 9 of
//! `docs/resonance-measurement-proposal.md`), and the macro names of the
//! limits, the last move's cruise speed and the shapers.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_config::{LoadOptions, PrinterConfig, ShaperConfig, ShaperKind};
use kiseki_gcode::Interpreter;
use kiseki_gcode::job::{Job, JobOptions, JobState, JobStatus};
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::{Machine, MachineOptions, Shapers, State};
use kiseki_sim::ChannelFault;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The fixture printer with an X shaper in the config and `extra` (macro
/// nodes) after it.
fn config(test: &str, extra: &str) -> PrinterConfig {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("gcode-shaper-restore-{test}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("top.kdl"),
        format!("format-version 1\ninclude \"ender3-skr-mini-test-fixture.kdl\"\n{extra}"),
    )
    .unwrap();
    let mut cfg = kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            dir.join("top.kdl"),
            &LoadOptions {
                board_dirs: vec![root().join("configs/boards")],
                include_dirs: vec![root().join("configs/printers")],
            },
        )
        .unwrap_or_else(|e| panic!("{e}")),
    );
    cfg.axes[0].input_shaper = Some(shaper(ShaperKind::Mzv, 40.0, 0.1));
    cfg
}

fn shaper(kind: ShaperKind, frequency: f64, damping: f64) -> ShaperConfig {
    ShaperConfig {
        kind,
        frequency,
        damping,
    }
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

/// From the console: X `zvd` 33 Hz (not the config's), Y `zv` 50 Hz; the
/// shapers a job must give back. Homed.
fn console_setup(m: &Machine) -> Shapers {
    let mut it = Interpreter::default();
    it.run_line(m, "G28", 1).unwrap();
    it.run_line(
        m,
        "SET_INPUT_SHAPER AXIS=X TYPE=zvd FREQUENCY=33 DAMPING=0.05",
        2,
    )
    .unwrap();
    it.run_line(m, "SET_INPUT_SHAPER AXIS=Y TYPE=zv FREQUENCY=50", 3)
        .unwrap();
    let s = m.shapers();
    assert_eq!(s.x, Some(shaper(ShaperKind::Zvd, 33.0, 0.05)));
    assert_eq!(s.y, Some(shaper(ShaperKind::Zv, 50.0, 0.1)));
    s
}

/// A job that changes both shapers, then moves back and forth for a long
/// while (about 20 s at 50 mm/s).
fn changing_job() -> String {
    let mut t = String::from(
        "G90\nSET_INPUT_SHAPER AXIS=X TYPE=mzv FREQUENCY=60 DAMPING=0.1\nSET_INPUT_SHAPER AXIS=Y TYPE=none\n\
         G1 X20 Y20 F3000\n",
    );
    for _ in 0..6 {
        t += "G1 X180 Y20\nG1 X180 Y180\nG1 X20 Y180\nG1 X20 Y20\n";
    }
    t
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

/// The job's own shapers are in force while it runs.
fn changed(m: &Machine) -> bool {
    m.shapers().x == Some(shaper(ShaperKind::Mzv, 60.0, 0.1)) && m.shapers().y.is_none()
}

#[test]
fn finished_job_restores_the_shapers_set_before_it() {
    let cfg = config("done", "");
    let (m, sim) = up(&cfg, 3);
    let before = console_setup(&m);
    let mut seen = false;
    let r = job(&changing_job()).run(&m, |_| seen |= changed(&m));
    assert_eq!(r.status.state, JobState::Done, "{:?}", r.output);
    assert!(seen, "the job's shapers were in force during it");
    // Those of the console, not the config's (X mzv 40).
    assert_eq!(m.shapers(), before);
    assert_eq!(m.state(), State::Ready);
    down(m, sim);
}

#[test]
fn job_that_changes_nothing_leaves_the_console_shapers() {
    let cfg = config("noop", "");
    let (m, sim) = up(&cfg, 4);
    let before = console_setup(&m);
    let r = job("G90\nG1 X50 Y50 F6000\nG1 X80 Y60\n").run(&m, |_| {
        assert_eq!(m.shapers(), before);
    });
    assert_eq!(r.status.state, JobState::Done, "{:?}", r.output);
    assert_eq!(m.shapers(), before);
    assert!(!r.output.iter().any(|l| l.contains("not restored")));
    down(m, sim);
}

#[test]
fn cancelled_job_restores_the_shapers() {
    let cfg = config("cancel", "");
    let (m, sim) = up(&cfg, 5);
    let before = console_setup(&m);
    let j = job(&changing_job());
    let h = j.handle();
    let mut asked = false;
    let r = j.run(&m, |s: &JobStatus| {
        if !asked && s.state == JobState::Running && s.read.lines > 20 && changed(&m) {
            asked = true;
            h.cancel();
        }
    });
    assert!(asked);
    assert_eq!(r.status.state, JobState::Cancelled, "{:?}", r.output);
    assert_eq!(m.state(), State::Ready);
    assert_eq!(m.shapers(), before);
    // The queue takes moves again, under the restored shapers.
    let q = m.queued_pose().unwrap();
    m.queue_move([Some(q[0] + 5.0), None, None], None, 50.0)
        .unwrap();
    m.wait_idle().unwrap();
    down(m, sim);
}

#[test]
fn aborted_job_restores_the_shapers() {
    let cfg = config("abort", "");
    let (m, sim) = up(&cfg, 6);
    let before = console_setup(&m);
    let j = job(&changing_job());
    let mut asked = false;
    let r = j.run(&m, |s: &JobStatus| {
        if !asked && s.state == JobState::Running && s.read.lines > 20 && changed(&m) {
            asked = true;
            m.abort();
        }
    });
    assert!(asked);
    assert!(
        matches!(r.status.state, JobState::Failed(_)),
        "{:?}",
        r.status.state
    );
    // An abort during motion faults the machine: the restore is made
    // Faulted, without recovering.
    assert!(matches!(m.state(), State::Faulted(_)), "{}", m.state());
    assert_eq!(m.shapers(), before);
    assert!(!r.output.iter().any(|l| l.contains("not restored")));
    down(m, sim);
}

#[test]
fn emergency_stopped_job_restores_the_shapers() {
    let cfg = config("estop", "");
    let (m, sim) = up(&cfg, 7);
    let before = console_setup(&m);
    let j = job(&changing_job());
    let mut asked = false;
    let r = j.run(&m, |s: &JobStatus| {
        if !asked && s.state == JobState::Running && s.read.lines > 20 && changed(&m) {
            asked = true;
            m.halt("emergency stop (test)");
        }
    });
    assert!(asked);
    assert!(matches!(r.status.state, JobState::Failed(_)));
    assert!(matches!(m.state(), State::Faulted(_)), "{}", m.state());
    assert_eq!(m.shapers(), before);
    down(m, sim);
}

#[test]
fn faulted_job_restores_the_shapers() {
    let cfg = config("fault", "");
    let (m, sim) = up(&cfg, 8);
    let before = console_setup(&m);
    let hc = cfg.heaters.iter().find(|h| h.name == "hotend").unwrap();
    let th = sim.device(hc.output.device).thermal();
    let j = job(&changing_job());
    let mut shorted = false;
    let r = j.run(&m, |s: &JobStatus| {
        if !shorted && s.state == JobState::Running && s.read.lines > 20 && changed(&m) {
            shorted = true;
            th.lock().unwrap().channel_fault[usize::from(hc.sensor.index)] =
                Some(ChannelFault::Short);
        }
    });
    assert!(shorted);
    assert!(
        matches!(r.status.state, JobState::Failed(_)),
        "{:?}",
        r.status.state
    );
    assert!(matches!(m.state(), State::Faulted(_)), "{}", m.state());
    assert_eq!(m.shapers(), before);
    // Nothing moves after the restore.
    let a = sim.motor_steps();
    m.clock().sleep(Duration::from_millis(500));
    assert_eq!(a, sim.motor_steps());
    down(m, sim);
}

/// A job that fails before it reads a line (the machine is not Ready)
/// leaves the shapers as they were.
#[test]
fn job_that_fails_to_start_leaves_the_shapers() {
    let cfg = config("nostart", "");
    let (m, sim) = up(&cfg, 9);
    let before = console_setup(&m);
    m.halt("test");
    let r = job(&changing_job()).run(&m, |_| {});
    assert!(matches!(r.status.state, JobState::Failed(_)));
    assert_eq!(m.shapers(), before);
    down(m, sim);
}

fn mac(name: &str, body: &str) -> String {
    format!("gcode-macro \"{name}\" {{\n    gcode #\"\"\"\n{body}\n        \"\"\"#\n}}\n")
}

/// Every new name read from a macro, against values set from G-code.
#[test]
fn macro_reads_limits_shapers_and_cruise() {
    let cfg = config(
        "names",
        &(mac(
            "SHOW",
            "        ECHO th {printer.motion.velocity} {printer.motion.accel} {printer.motion.square_corner_velocity}\n\
             \x20       ECHO kin {printer.config.kinematics.max_velocity} {printer.config.kinematics.max_accel} {printer.config.kinematics.square_corner_velocity}\n\
             \x20       ECHO sx {printer.shaper.x.type} {printer.shaper.x.frequency} {printer.shaper.x.damping}\n\
             \x20       ECHO sy {printer.shaper.y.type}\n\
             \x20       ECHO cruise {printer.motion.last_move.cruise}",
        ) + &mac("YFREQ", "        ECHO {printer.shaper.y.frequency}")),
    );
    let k = &cfg.kinematics;
    let (m, sim) = up(&cfg, 10);
    let mut it = Interpreter::default();
    // Before any move: the cruise speed is unavailable (an error).
    it.run_line(&m, "G28", 1).unwrap();
    let e = it.run_line(&m, "SHOW", 2).unwrap_err().to_string();
    assert!(
        e.contains("printer.motion.last_move.cruise: no move queued"),
        "{e}"
    );
    it.run_line(
        &m,
        "SET_VELOCITY_LIMIT VELOCITY=40 ACCEL=300 SQUARE_CORNER_VELOCITY=3",
        3,
    )
    .unwrap();
    it.run_line(&m, "SET_INPUT_SHAPER AXIS=Y TYPE=none", 4)
        .unwrap();
    // A move asking 200 mm/s, cut to 40 by the toolhead limit.
    it.run_line(&m, "G1 X150 F12000", 5).unwrap();
    let cruise = m.last_queued_move().1.unwrap();
    assert!(cruise <= 40.0 && cruise > 39.0, "{cruise}");
    let out = it.run_line(&m, "SHOW", 6).unwrap().unwrap_or_default();
    let want = [
        "th 40 300 3".to_string(),
        format!(
            "kin {} {} {}",
            k.max_velocity, k.max_accel, k.square_corner_velocity
        ),
        "sx mzv 40 0.1".to_string(),
        "sy none".to_string(),
        format!(
            "cruise {}",
            kiseki_config::macros::Num::from_f64(cruise).unwrap()
        ),
    ];
    for w in &want {
        assert!(out.contains(w.as_str()), "missing `{w}` in {out}");
    }
    let e = it.run_line(&m, "YFREQ", 7).unwrap_err().to_string();
    assert!(
        e.contains("printer.shaper.y.frequency: no input shaper on Y"),
        "{e}"
    );
    m.wait_idle().unwrap();
    down(m, sim);
}

/// In a job, `printer.motion.last_move.cruise` reads only the job's own moves:
/// a move of the console before the job is not seen.
#[test]
fn last_move_cruise_is_scoped_to_the_job() {
    let cfg = config(
        "cruisejob",
        &mac(
            "CRUISE",
            "        ECHO cruise {printer.motion.last_move.cruise}",
        ),
    );
    let (m, sim) = up(&cfg, 11);
    let mut it = Interpreter::default();
    it.run_line(&m, "G28", 1).unwrap();
    it.run_line(&m, "G1 X50 F3000", 2).unwrap();
    m.wait_idle().unwrap();
    assert!(m.last_queued_move().1.is_some());
    let r = job("CRUISE\n").run(&m, |_| {});
    let JobState::Failed(why) = &r.status.state else {
        panic!("{:?}", r.status.state);
    };
    assert!(why.contains("no move queued in this job yet"), "{why}");
    // After a move of its own, the job reads it (50 mm/s asked).
    let r = job("G90\nG1 X80 F3000\nCRUISE\n").run(&m, |_| {});
    assert_eq!(r.status.state, JobState::Done, "{:?}", r.output);
    assert!(r.output.iter().any(|l| l == "cruise 50"), "{:?}", r.output);
    down(m, sim);
}

/// The restore comes after the heaters are switched off: whenever an
/// observer sees the shapers given back, the hotend target is already 0.
/// A guard only: the restore never waits at a job end (the queue is
/// empty), so both happen in one virtual instant and swapping their order
/// in `Job::run` is not caught here; the order is stated in a comment
/// there (review finding 1).
#[test]
fn heaters_are_off_before_the_shapers_come_back() {
    let cfg = config("order", "");
    let (m, sim) = up(&cfg, 12);
    let before = console_setup(&m);
    let text = "G90\nM104 S150\nSET_INPUT_SHAPER AXIS=X TYPE=mzv FREQUENCY=60 DAMPING=0.1\n\
                SET_INPUT_SHAPER AXIS=Y TYPE=none\nG1 X60 Y60 F6000\nG1 X90 Y60\n";
    let done = AtomicBool::new(false);
    let (r, seen_heat, bad, samples) = std::thread::scope(|s| {
        let obs = m
            .clock()
            .spawn_scoped(s, "observer", || {
                let (mut heat, mut bad, mut n, mut in_job) = (false, 0u32, 0u32, false);
                while !done.load(Ordering::SeqCst) && n < 50_000 {
                    // Shapers first, then the target: a restore seen
                    // implies all_off already ran.
                    let sh = m.shapers();
                    let t = m
                        .temperatures()
                        .iter()
                        .find(|h| h.name == "hotend")
                        .map_or(0.0, |h| h.target);
                    if changed(&m) {
                        in_job = true;
                    }
                    if t > 0.0 {
                        heat = true;
                    }
                    if in_job && sh == before && t > 0.0 {
                        bad += 1;
                    }
                    n += 1;
                    m.clock().sleep(Duration::from_millis(1));
                }
                (heat, bad, n)
            })
            .unwrap();
        let r = job(text).run(&m, |_| {});
        done.store(true, Ordering::SeqCst);
        let (heat, bad, n) = obs.join().unwrap();
        (r, heat, bad, n)
    });
    assert_eq!(r.status.state, JobState::Done, "{:?}", r.output);
    assert!(seen_heat && samples > 10, "{seen_heat} {samples}");
    assert_eq!(bad, 0, "shapers restored while the heater was still on");
    assert_eq!(m.shapers(), before);
    down(m, sim);
}
