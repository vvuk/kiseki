// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! K-819: while a job waits for its queued motion (after the file's last
//! line, or at a flush point such as `M400`), cancel, pause and console
//! lines are served as between lines, on the simulated Ender 3 in
//! virtual time. The file is read completely within the first second (two
//! 100 mm moves at 5 mm/s sit in the queue), so everything asked 5 s in
//! arrives during the final drain.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_gcode::Interpreter;
use kiseki_gcode::job::{InjectError, Job, JobOptions, JobState, JobStatus};
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::{Machine, MachineOptions, MotorOffset, OffsetBounds, State};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The issue's file: about 40 s of motion after the last line is read.
const FILE: &str = "G1 X50 Y50 F6000\nM220 S50\nG1 X150 F600\nG1 X50 F600\n";

fn bring_up(seed: u64) -> (SimPrinter, Machine) {
    let cfg = kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../configs/printers/ender3-skr-mini-test-fixture.kdl"),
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
            clock: Some(kiseki_time::World::new(seed)),
            start: Some([30.0, 30.0, 4.0]),
            ..SimOptions::default()
        },
    )
    .unwrap();
    let m = Machine::start(cfg, links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    Interpreter::default()
        .run(&m, "G28\nG1 Z5 F3000\nM400\n".as_bytes(), |_| {})
        .unwrap();
    (sim, m)
}

fn down(m: Machine, sim: SimPrinter) {
    let _ = m.shutdown();
    drop(m);
    sim.stop();
}

fn job(text: &str) -> Job {
    Job::from_text(
        "drain.gcode",
        text.to_string(),
        JobOptions {
            status_interval: Duration::from_millis(100),
            ..JobOptions::default()
        },
    )
}

/// Run `f` on a clock thread `after` the job starts; returns the thread.
fn later(
    m: &Machine,
    after: Duration,
    f: impl FnOnce() + Send + 'static,
) -> kiseki_time::Joiner<()> {
    let clk = m.clock().clone();
    m.clock()
        .spawn("drain-test", move || {
            clk.sleep(after);
            f();
        })
        .unwrap()
}

/// Every line read, the motion still running: a cancel 5 s in is acted on
/// at once (Cancelling within a second, the rest of the queue dropped),
/// the job ends `cancelled` with the toolhead at rest short of the file's
/// end, heaters and fans off, the machine Ready.
///
/// The job does not end at once: a cancel lets the move under way finish
/// (moves are committed whole; user decision 2026-12-15, K-825), so here
/// the whole first 100 mm move at 5 mm/s runs, ending about 21 s in (a
/// cancel in the last 250 ms of a move would run the next one too). The test pins
/// the stop within that move, against 41 s and `done` without the fix.
#[test]
fn a_cancel_during_the_final_drain_is_acted_on_at_once() {
    run_cancel(FILE, 4);
}

/// The same at a flush point inside the file: a cancel while `M400` waits
/// for the motion ahead of it is not held back until the motion ends.
#[test]
fn a_cancel_while_m400_waits_is_acted_on_at_once() {
    run_cancel(
        "G1 X50 Y50 F6000\nM220 S50\nG1 X150 F600\nG1 X50 F600\nM400\nG1 X60 F600\n",
        5,
    );
}

fn run_cancel(text: &str, lines_read: usize) {
    let (sim, m) = bring_up(81);
    let clk = m.clock().clone();
    let j = job(text);
    let h = j.handle();
    let t0 = clk.now();
    let cancel = later(&m, Duration::from_secs(5), move || h.cancel());
    let mut cancelling_at = None;
    let r = j.run(&m, |s: &JobStatus| {
        if s.state == JobState::Cancelling && cancelling_at.is_none() {
            cancelling_at = Some(clk.elapsed(t0));
        }
    });
    let took = clk.elapsed(t0);
    cancel.join().unwrap();
    assert_eq!(r.status.state, JobState::Cancelled, "{:?}", r.output);
    assert_eq!(r.status.read.lines, lines_read);
    let cancelling_at = cancelling_at.expect("never Cancelling");
    assert!(
        cancelling_at < Duration::from_secs(6),
        "the cancel at 5 s was acted on only at {cancelling_at:?}"
    );
    // The move under way runs out (decided, K-825), nothing after it.
    assert!(
        took < Duration::from_secs(23),
        "the cancel at 5 s ended the job only at {took:?}"
    );
    assert_eq!(m.state(), State::Ready);
    assert!(m.queue_health().idle);
    // Stopped mid-move, at rest where the queued view says.
    let p = sim.toolhead();
    let q = m.queued_pose().unwrap();
    for i in 0..3 {
        assert!((p[i] - q[i]).abs() < 0.01, "{p:?} {q:?}");
    }
    // Not back at X50: the return move was dropped.
    assert!(p[0] > 100.0, "{p:?}");
    assert!(m.temperatures().iter().all(|h| h.target == 0.0));
    assert!(m.fans().iter().all(|f| f.duty == 0.0), "{:?}", m.fans());
    down(m, sim);
}

/// A pause 5 s into the final drain: Pausing at once, Paused when the
/// queued motion has run; resume ends the job `done` (nothing is left).
#[test]
fn a_pause_during_the_final_drain_pauses_and_resume_ends_the_job() {
    let (sim, m) = bring_up(82);
    let clk = m.clock().clone();
    let j = job(FILE);
    let h = j.handle();
    let t0 = clk.now();
    let pause = later(&m, Duration::from_secs(5), {
        let h = h.clone();
        move || h.pause()
    });
    let (mut pausing_at, mut resumed) = (None, false);
    let r = j.run(&m, |s: &JobStatus| {
        if s.state == JobState::Pausing && pausing_at.is_none() {
            pausing_at = Some(clk.elapsed(t0));
        }
        if s.state == JobState::Paused && s.paused >= Duration::from_secs(3) && !resumed {
            resumed = true;
            h.resume();
        }
    });
    pause.join().unwrap();
    assert_eq!(r.status.state, JobState::Done, "{:?}", r.output);
    let pausing_at = pausing_at.expect("never Pausing");
    assert!(
        pausing_at < Duration::from_secs(6),
        "the pause at 5 s was seen only at {pausing_at:?}"
    );
    assert!(resumed, "never Paused");
    assert!(
        r.status.paused >= Duration::from_secs(3),
        "{:?}",
        r.status.paused
    );
    // The whole file ran: back at X50.
    let p = sim.toolhead();
    assert!((p[0] - 50.0).abs() < 0.01, "{p:?}");
    down(m, sim);
}

/// A console line given 5 s into the final drain is run and answered
/// within about a second, not when the job ends.
#[test]
fn a_console_line_during_the_final_drain_is_served() {
    let (sim, m) = bring_up(83);
    let clk = m.clock().clone();
    let j = job(FILE);
    let h = j.handle();
    let t0 = clk.now();
    type Answer = (Duration, Result<Vec<String>, InjectError>);
    let answer: Arc<Mutex<Option<Answer>>> = Arc::new(Mutex::new(None));
    let give = later(&m, Duration::from_secs(5), {
        let (a, clk) = (answer.clone(), clk.clone());
        move || {
            h.inject(
                "M106 S255",
                Box::new(move |r| *a.lock().unwrap() = Some((clk.elapsed(t0), r))),
            );
        }
    });
    let mut fan_seen = false;
    let r = j.run(&m, |s: &JobStatus| {
        if s.state == JobState::Running && m.fans().iter().any(|f| f.duty > 0.99) {
            fan_seen = true;
        }
    });
    give.join().unwrap();
    assert_eq!(r.status.state, JobState::Done, "{:?}", r.output);
    let (at, res) = answer.lock().unwrap().take().expect("no answer");
    assert!(res.is_ok(), "{res:?}");
    assert!(at < Duration::from_secs(6), "answered only at {at:?}");
    assert!(fan_seen, "the fan never ran during the job");
    down(m, sim);
}

/// Every command in the drain set (`flushes`) drains with cancel served:
/// a cancel 1.5 s in, while the command waits for a 3 s move ahead of it,
/// goes Cancelling within half a second and the command never runs. With
/// the command's own plain wait instead, the cancel is seen only when the
/// move has run (about 3.4 s), or the command runs and fails.
#[test]
fn every_flush_command_serves_a_cancel_while_it_waits_for_the_motion() {
    for cmd in [
        "G28",
        "M109 S40",
        "M190 S40",
        "M84",
        "M17",
        "FORCE_MOVE X=1",
        "Z_TILT_ADJUST",
        "STALLGUARD_TUNE AXIS=X",
        "BED_MESH_CALIBRATE",
        "BED_MESH_CLEAR",
    ] {
        let (sim, m) = bring_up(84);
        let clk = m.clock().clone();
        let j = job(&format!(
            "G1 X50 Y50 F6000\nG1 X80 F600\n{cmd}\nG1 X20 F6000\n"
        ));
        let h = j.handle();
        let t0 = clk.now();
        let cancel = later(&m, Duration::from_millis(1500), move || h.cancel());
        let mut cancelling_at = None;
        let r = j.run(&m, |s: &JobStatus| {
            if s.state == JobState::Cancelling && cancelling_at.is_none() {
                cancelling_at = Some(clk.elapsed(t0));
            }
        });
        cancel.join().unwrap();
        assert_eq!(r.status.state, JobState::Cancelled, "{cmd}: {:?}", r.output);
        assert_eq!(r.status.read.lines, 3, "{cmd}");
        let at = cancelling_at.unwrap_or_else(|| panic!("{cmd}: never Cancelling"));
        assert!(
            at < Duration::from_secs(2),
            "{cmd}: the cancel at 1.5 s was acted on only at {at:?}"
        );
        // The command did not run: still homed, the motors on.
        assert_eq!(m.homed(), [true; 3], "{cmd}");
        let p = sim.toolhead();
        assert!((p[0] - 80.0).abs() < 0.01, "{cmd}: {p:?}");
        down(m, sim);
    }
}

/// A pause in the drain before `G28` / `M109`: Pausing at once, Paused
/// with `done` short of that line (it has not run), a console line served
/// while paused; resume runs the command and the rest of the file.
#[test]
fn a_pause_before_g28_or_m109_pauses_before_the_command() {
    // G92 X0 at X20, then X10: machine X30.
    run_pause(
        "G1 X50 Y50 F6000\nG1 X150 F600\nG28\nG1 X20 Y20 F6000\nG92 X0\nG1 X10 F6000\nM400\n",
        "M114",
        [30.0, 20.0],
    );
    // M104 while paused, then M109's own target wins.
    let targets = run_pause(
        "G1 X50 Y50 F6000\nG1 X150 F600\nM109 S40\nG1 X20 F6000\n",
        "M104 S30",
        [20.0, 50.0],
    );
    assert!(
        targets.iter().any(|t| (*t - 40.0).abs() < 1e-9),
        "{targets:?}"
    );
}

/// `M17` in Ready waits for the queued motion (motor groups, K-841): the
/// job runner drains before it, so a pause while the motion ahead of it
/// runs is honoured at once, not when `enable`'s own wait ends; resume
/// runs `M17` and the rest, ending where the file without `M17` ends.
#[test]
fn a_pause_before_m17_pauses_before_the_command() {
    run_pause(
        "G1 X50 Y50 F6000\nG1 X150 F600\nM17\nG1 X20 F6000\n",
        "M114",
        [20.0, 50.0],
    );
}

fn run_pause(text: &str, console: &'static str, end: [f64; 2]) -> Vec<f64> {
    let (sim, m) = bring_up(85);
    let clk = m.clock().clone();
    let j = job(text);
    let h = j.handle();
    let t0 = clk.now();
    let pause = later(&m, Duration::from_secs(3), {
        let h = h.clone();
        move || h.pause()
    });
    let answered = Arc::new(Mutex::new(None));
    let (mut pausing_at, mut paused_at) = (None, None);
    let (mut resumed, mut targets) = (false, Vec::new());
    let r = j.run(&m, |s: &JobStatus| {
        if s.state == JobState::Pausing && pausing_at.is_none() {
            pausing_at = Some(clk.elapsed(t0));
        }
        if s.state == JobState::Paused && paused_at.is_none() {
            paused_at = Some((s.read.lines, s.done.lines));
            let a = answered.clone();
            h.inject(console, Box::new(move |r| *a.lock().unwrap() = Some(r)));
        }
        if s.state == JobState::Paused && s.paused >= Duration::from_secs(2) && !resumed {
            resumed = true;
            h.resume();
        }
        if resumed {
            targets.push(
                m.temperatures()
                    .iter()
                    .map(|h| h.target)
                    .fold(0.0, f64::max),
            );
        }
    });
    pause.join().unwrap();
    assert_eq!(r.status.state, JobState::Done, "{:?}", r.output);
    let at = pausing_at.expect("never Pausing");
    assert!(
        at < Duration::from_secs(4),
        "the pause at 3 s was seen only at {at:?}"
    );
    // Paused in the drain before line 3: read it, not run it.
    assert_eq!(paused_at, Some((3, 2)), "(read, done) lines when Paused");
    let res = answered
        .lock()
        .unwrap()
        .take()
        .expect("console line not answered");
    assert!(res.is_ok(), "{res:?}");
    assert_eq!(m.homed(), [true; 3]);
    let p = sim.toolhead();
    assert!(
        (p[0] - end[0]).abs() < 0.01 && (p[1] - end[1]).abs() < 0.01,
        "{p:?}"
    );
    down(m, sim);
    targets
}

/// No offset until it is armed, then more than it promised.
struct Armed(Arc<AtomicBool>);

impl MotorOffset for Armed {
    fn bounds(&self) -> OffsetBounds {
        OffsetBounds::new(1.0, 1000.0, &[])
    }
    fn eval(&self, _: u32, _: &[f64], _: &[f64], _: &[f64], out: &mut [f64]) {
        out.fill(if self.0.load(Relaxed) { 9.0 } else { 0.0 });
    }
}

/// The queue stops by itself (here for a motion stage that breaks its
/// promise) while the job waits for room in it, and what the job does next is
/// to queue a marker of its progress. The queue tells of a stop once, so the
/// job learns of it there: it fails, with the line.
#[test]
fn a_stop_that_meets_a_marker_fails_the_job() {
    let moves = |layers: &str| -> String {
        let one = |i: usize| format!("G1 X{} F600\n{layers}", 50 + 20 * (i % 2));
        (0..10).map(one).collect()
    };
    // At the fifth move, with a marker per layer; and at the last line,
    // where the marker is that of the file's end.
    for (text, at, starts) in [
        (moves(";LAYER:1\n;LAYER:2\n"), 13, "line 14: "),
        (moves(""), 10, "motor-offset stage "),
    ] {
        let (sim, m) = bring_up(83);
        let armed = Arc::new(AtomicBool::new(false));
        m.motor_offset_install(0, Arc::new(Armed(armed.clone())), &[])
            .unwrap();
        let r = job(&text).run(&m, |s: &JobStatus| {
            if s.read.lines == at {
                armed.store(true, Relaxed);
            }
        });
        let e = match &r.status.state {
            JobState::Failed(e) => e,
            s => panic!("{s}: {:?}", r.output),
        };
        assert!(e.starts_with(starts) && e.contains("max_offset"), "{e}");
        down(m, sim);
    }
}
