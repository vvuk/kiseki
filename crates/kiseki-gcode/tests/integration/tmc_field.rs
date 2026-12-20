// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `SET_TMC_FIELD` in G-code on the Sovol Zero simulation, in virtual
//! time: the replies on the console (what was set; unpowered, position and
//! levelling no longer valid with VALUE=0; the axes unhomed on the way
//! back; nothing to unhome for the extruder), a refused field, the G92
//! offset of an axis it unhomes, the command in a job file (moves after
//! VALUE=0 run, the job ends Done) and refused from the console while a
//! job prints or is paused.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_gcode::Interpreter;
use kiseki_gcode::job::{Job, JobOptions, JobState, JobStatus};
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::{Machine, MachineOptions, State};
use std::path::{Path, PathBuf};
use std::time::Duration;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn up(seed: u64) -> (Machine, SimPrinter) {
    let cfg = kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            root().join("configs/sim/sovol-zero-sim.kdl"),
            &LoadOptions {
                board_dirs: vec![root().join("configs/boards"), root().join("configs/sim")],
                ..Default::default()
            },
        )
        .unwrap(),
    );
    let (sim, links) = SimPrinter::spawn(
        &cfg,
        &SimOptions {
            clock: Some(kiseki_time::World::new(seed)),
            start: Some([75.0, 75.0, 20.0]),
            ..SimOptions::default()
        },
    )
    .unwrap();
    let m = Machine::start(cfg, links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    (m, sim)
}

fn down(m: Machine, sim: SimPrinter) {
    let _ = m.shutdown();
    drop(m);
    sim.stop();
}

fn toff_of(sim: &SimPrinter, motor: usize) -> u32 {
    sim.device(0).tmc().lock().unwrap().spi[motor]
        .as_ref()
        .unwrap()
        .raw(0x6C)
        & 0xF
}

#[test]
fn console_replies_refused_field_and_offsets() {
    let (m, sim) = up(61);
    let mut it = Interpreter::default();
    it.run_line(&m, "G28", 1).unwrap();
    it.run_line(&m, "G92 X100 Z5", 2).unwrap();
    assert_ne!(it.offset[0], 0.0);
    let z_offset = it.offset[2];
    assert_ne!(z_offset, 0.0);
    let r = it
        .run_line(&m, "SET_TMC_FIELD STEPPER=belt-a FIELD=toff VALUE=0", 3)
        .unwrap()
        .unwrap();
    assert!(r.starts_with("stepper `belt-a`: toff 0 (was 3)"), "{r}");
    assert!(r.contains("now unpowered"), "{r}");
    assert!(
        r.contains("the machine's position (X and Y) and levelling state are no longer valid"),
        "{r}"
    );
    assert!(r.contains("home again and redo any levelling"), "{r}");
    // Never the claim that the toolhead stands still (the other belt
    // still moves it).
    assert!(!r.contains("does not follow"), "{r}");
    assert_eq!(toff_of(&sim, 0), 0);
    let e = it
        .run_line(&m, "SET_TMC_FIELD STEPPER=belt-a FIELD=tbl VALUE=1", 4)
        .unwrap_err()
        .to_string();
    assert!(
        e.contains("FIELD `tbl` is not supported (supported: toff)"),
        "{e}"
    );
    let e = it
        .run_line(&m, "SET_TMC_FIELD STEPPER=nope FIELD=toff VALUE=1", 5)
        .unwrap_err()
        .to_string();
    assert!(e.contains("no stepper `nope`"), "{e}");
    // Moves after VALUE=0 run; the axes stay homed.
    it.run_line(&m, "G1 X30 Y40 F6000", 6).unwrap();
    it.run_line(&m, "M400", 7).unwrap();
    assert_eq!(m.homed(), [true; 3]);
    let r = it
        .run_line(&m, "SET_TMC_FIELD STEPPER=belt-a FIELD=TOFF VALUE=3", 8)
        .unwrap()
        .unwrap();
    assert!(r.starts_with("stepper `belt-a`: toff 3 (was 0)"), "{r}");
    assert!(r.contains("X and Y unhomed"), "{r}");
    assert!(!r.contains("unpowered"), "{r}");
    assert_eq!(m.homed(), [false, false, true]);
    // The G92 offsets of the axes it unhomed went with their homing; Z's
    // stays.
    assert_eq!(&it.offset[..2], [0.0, 0.0]);
    assert_eq!(it.offset[2], z_offset);
    it.run_line(&m, "G28 X Y", 9).unwrap();
    assert_eq!(m.state(), State::Ready);
    down(m, sim);
}

#[test]
fn in_a_job_file() {
    let (m, sim) = up(62);
    let j = Job::from_text(
        "toff.gcode",
        "G28\n\
         SET_TMC_FIELD STEPPER=belt-a FIELD=toff VALUE=0\n\
         SET_TMC_FIELD STEPPER=belt-b FIELD=toff VALUE=0\n\
         G1 X20 Y20 F30000\n\
         G1 X120 Y120\n\
         SET_TMC_FIELD STEPPER=belt-a FIELD=toff VALUE=3\n\
         SET_TMC_FIELD STEPPER=belt-b FIELD=toff VALUE=3\n"
            .to_string(),
        JobOptions {
            status_interval: Duration::from_millis(100),
            ..JobOptions::default()
        },
    );
    let steps = sim.motor_steps();
    let r = j.run(&m, |_| {});
    assert_eq!(r.status.state, JobState::Done, "{:?}", r.output);
    let out = r.output.join("\n");
    assert!(out.contains("now unpowered"), "{out}");
    assert!(out.contains("X and Y unhomed"), "{out}");
    assert_ne!(sim.motor_steps()[0], steps[0]);
    assert_eq!((toff_of(&sim, 0), toff_of(&sim, 1)), (3, 3));
    assert_eq!(m.homed(), [false, false, true]);
    down(m, sim);
}

/// The extruder's reply: unpowered, and no axis to unhome.
#[test]
fn the_extruder_reply_promises_no_unhoming() {
    let (m, sim) = up(63);
    let mut it = Interpreter::default();
    it.run_line(&m, "G28", 1).unwrap();
    let r = it
        .run_line(&m, "SET_TMC_FIELD STEPPER=extruder FIELD=toff VALUE=0", 2)
        .unwrap()
        .unwrap();
    assert!(r.contains("now unpowered"), "{r}");
    assert!(r.contains("it moves no axis"), "{r}");
    assert!(r.contains("unhomes nothing"), "{r}");
    let r = it
        .run_line(&m, "SET_TMC_FIELD STEPPER=extruder FIELD=toff VALUE=5", 3)
        .unwrap()
        .unwrap();
    assert!(!r.contains("unhomed"), "{r}");
    assert_eq!(m.homed(), [true; 3]);
    down(m, sim);
}

/// From the console while a job prints, and while it is paused: refused
/// by the allow-list, nothing written; the job runs to its end.
#[test]
fn refused_from_the_console_during_a_job_and_a_pause() {
    use std::sync::{Arc, Mutex};
    let (m, sim) = up(64);
    let j = Job::from_text(
        "slow.gcode",
        "G28\n\
         G1 X20 Y20 F1200\n\
         G1 X120 Y120\n\
         G1 X20 Y20\n\
         G1 X120 Y120\n"
            .to_string(),
        JobOptions {
            status_interval: Duration::from_millis(100),
            ..JobOptions::default()
        },
    );
    let h = j.handle();
    let answers: Arc<Mutex<Vec<String>>> = Arc::default();
    let send = |h: &kiseki_gcode::job::JobHandle, a: &Arc<Mutex<Vec<String>>>| {
        let a = a.clone();
        h.inject(
            "SET_TMC_FIELD STEPPER=belt-a FIELD=toff VALUE=0",
            Box::new(move |r| {
                a.lock().unwrap().push(match r {
                    Ok(o) => format!("ok {}", o.join("|")),
                    Err(e) => format!("err {e}"),
                });
            }),
        );
    };
    let (mut running_sent, mut paused_sent, mut resumed) = (false, false, false);
    let r = j.run(&m, |s: &JobStatus| {
        if !running_sent && s.state == JobState::Running && s.elapsed > Duration::from_secs(3) {
            running_sent = true;
            send(&h, &answers);
            h.pause();
        }
        if s.state == JobState::Paused && !paused_sent {
            paused_sent = true;
            send(&h, &answers);
        }
        if paused_sent && !resumed && answers.lock().unwrap().len() == 2 {
            resumed = true;
            h.resume();
        }
    });
    assert_eq!(r.status.state, JobState::Done, "{:?}", r.output);
    let a = answers.lock().unwrap().clone();
    assert_eq!(a.len(), 2, "{a:?}");
    for x in &a {
        assert!(
            x.starts_with("err ") && x.contains("SET_TMC_FIELD is not allowed from the console"),
            "{x}"
        );
    }
    assert_eq!(toff_of(&sim, 0), 3);
    down(m, sim);
}
