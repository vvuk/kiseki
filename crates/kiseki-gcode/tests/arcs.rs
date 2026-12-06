// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! G2/G3 arcs on the simulated cartesian printer, in virtual time.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_gcode::job::{Job, JobOptions, JobState, JobStatus};
use kiseki_gcode::{GcodeError, Interpreter};
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::{Machine, MachineError, MachineOptions};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn bring_up(seed: u64) -> (SimPrinter, Machine) {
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
            clock: Some(kiseki_time::World::new(seed)),
            start: Some([30.0, 30.0, 4.0]),
            ..SimOptions::default()
        },
    )
    .unwrap();
    let m = Machine::start(cfg, links, MachineOptions::default()).unwrap();
    // Motion only: the hotend stays cold.
    m.set_extrusion_guard(std::sync::Arc::new(kiseki_machine::AllowExtrusion));
    m.enable().unwrap();
    (sim, m)
}

fn run(it: &mut Interpreter, m: &Machine, prog: &str) {
    it.run(m, prog.as_bytes(), |_| {}).unwrap();
}

/// The modal state an arc must not touch when refused.
fn state(it: &Interpreter, m: &Machine) -> ([f64; 4], f64, f64, usize, [f64; 4]) {
    (m.queued_pose().unwrap(), it.e, it.feed, it.moves, it.offset)
}

/// E under M82 and M83, the flow factor, G91, G92 offsets, a helix, and
/// the logical end point landed exactly.
#[test]
fn arcs_follow_the_modes_of_g1() {
    let (sim, m) = bring_up(11);
    let mut it = Interpreter::default();
    run(
        &mut it,
        &m,
        "G28\nG1 Z2 F600\nG1 X100 Y100 F6000\nM82\nG92 E0\n",
    );
    // M82: from E0 to E3 over a half circle, then to E5 over a quarter.
    let e0 = m.queued_pose().unwrap()[3];
    let n0 = it.moves;
    run(&mut it, &m, "G2 X120 Y100 I10 J0 E3\n");
    assert!(it.moves - n0 > 10, "chords {}", it.moves - n0);
    let q = m.queued_pose().unwrap();
    assert_eq!([q[0], q[1], q[2]], [120.0, 100.0, 2.0]);
    assert!((q[3] - e0 - 3.0).abs() < 1e-9, "{}", q[3] - e0);
    assert_eq!(it.e, 3.0);
    run(&mut it, &m, "G3 X110 Y110 R10 E5\n");
    let q = m.queued_pose().unwrap();
    assert_eq!([q[0], q[1]], [110.0, 110.0]);
    assert!((q[3] - e0 - 5.0).abs() < 1e-9);
    assert_eq!(it.e, 5.0);
    // M83 with M221 50 %: E2 relative feeds 1 mm.
    run(
        &mut it,
        &m,
        "M83\nM221 S50\nG2 X100 Y100 R-10 E2\nM221 S100\n",
    );
    let q = m.queued_pose().unwrap();
    assert_eq!([q[0], q[1]], [100.0, 100.0]);
    assert!((q[3] - e0 - 6.0).abs() < 1e-9, "{}", q[3] - e0);
    assert!((it.e - 7.0).abs() < 1e-12);
    // G91: the end relative to the start, a full-turn helix up 1 mm.
    run(&mut it, &m, "G91\nG3 X0 Y0 Z1 I5 J0 E1\nG90\n");
    let q = m.queued_pose().unwrap();
    assert!((q[0] - 100.0).abs() < 1e-9 && (q[1] - 100.0).abs() < 1e-9);
    assert!((q[2] - 3.0).abs() < 1e-9, "{q:?}");
    assert!((q[3] - e0 - 7.0).abs() < 1e-9);
    // G92: logical X0 Y0 at machine (100, 100); an arc in logical
    // coordinates ends at machine (100, 120).
    run(&mut it, &m, "G92 X0 Y0\nG2 X0 Y20 I0 J10\nM400\n");
    let q = m.queued_pose().unwrap();
    assert!((q[0] - 100.0).abs() < 1e-9 && (q[1] - 120.0).abs() < 1e-9);
    assert_eq!(
        it.run_line(&m, "M114", 99).unwrap().unwrap(),
        "X:0.0000 Y:20.0000 Z:3.0000 E:8.0000"
    );
    let p = sim.toolhead();
    assert!(
        (p[0] - 100.0).abs() < 1e-9 && (p[1] - 120.0).abs() < 1e-9 && (p[2] - 3.0).abs() < 1e-9,
        "{p:?}"
    );
    m.shutdown().unwrap();
    drop(m);
    sim.stop();
}

/// Every malformed arc is refused, queues nothing and leaves position, E
/// and F as they were.
#[test]
fn malformed_arcs_change_nothing() {
    let (sim, m) = bring_up(12);
    let mut it = Interpreter::default();
    // Unhomed: refused first.
    let before = state(&it, &m);
    match it.run_line(&m, "G2 X10 Y10 I5 J5", 1) {
        Err(GcodeError::Machine {
            source: MachineError::NotHomed { .. },
            ..
        }) => {}
        r => panic!("{r:?}"),
    }
    assert_eq!(state(&it, &m), before);
    run(
        &mut it,
        &m,
        "G28\nG1 Z2 F600\nG1 X100 Y100 F3000\nM82\nG92 E4\n",
    );
    let before = state(&it, &m);
    for (line, want) in [
        ("G2 X110 Y100 F9000 E9", "needs the centre"),
        ("G2 X110 Y100 I5 R5 E9", "not both"),
        ("G3 X110 Y100 J1 R5 E9", "not both"),
        ("G2 X110 Y100 R0 E9", "zero radius"),
        ("G2 X110 Y100 K5", "unsupported word `K`"),
    ] {
        match it.run_line(&m, line, 2) {
            Err(GcodeError::Parse { msg, .. }) => assert!(msg.contains(want), "{line}: {msg}"),
            r => panic!("{line}: {r:?}"),
        }
        assert_eq!(state(&it, &m), before, "{line}");
    }
    for (line, want) in [
        ("G2 X130 Y100 R10 F9000 E9", "too small"),
        ("G3 X100 Y100 R10 F9000 E9", "full circle needs I/J"),
        ("G2 X110 Y100 I0 J0 F9000 E9", "zero radius"),
        ("G2 X120 Y102 I10 J0 F9000 E9", "not on the circle"),
        ("G2 X120.2 Y100 I10 F9000 E9", "not on the circle"),
        // Both ends inside the limits, the arc bulges below Y 0.
        ("G2 X100 Y100 I0 J-60 F9000 E9", "outside"),
        ("G3 X100 Y100 Z300 I5 F9000 E9", "outside"),
    ] {
        match it.run_line(&m, line, 3) {
            Err(GcodeError::Machine { source, .. }) => {
                let msg = source.to_string();
                assert!(msg.contains(want), "{line}: {msg}");
            }
            r => panic!("{line}: {r:?}"),
        }
        assert_eq!(state(&it, &m), before, "{line}");
    }
    // A good arc after the refusals starts from the same place.
    run(&mut it, &m, "G2 X120 Y100 I10 J0 E5\nM400\n");
    let q = m.queued_pose().unwrap();
    assert_eq!([q[0], q[1]], [120.0, 100.0]);
    assert_eq!(it.e, 5.0);
    m.shutdown().unwrap();
    drop(m);
    sim.stop();
}

/// A small file of arcs, all on one circle of radius 10 around (110,
/// 110): the sampled toolhead stays within the chord tolerance (plus the
/// step resolution) of the circle, goes all the way round, and ends where
/// the last arc ends.
#[test]
fn arc_file_follows_the_circle_end_to_end() {
    let (sim, m) = bring_up(13);
    let m = std::sync::Arc::new(m);
    let prog = std::fs::read_to_string(root().join("configs/printers/arcs.gcode")).unwrap();
    let clk = m.clock().clone();
    let runner = {
        let m = m.clone();
        clk.spawn("printer", move || {
            let mut it = Interpreter::default();
            it.run(&m, prog.as_bytes(), |_| {})
                .map_err(|e| e.to_string())
                .map(|_| it.moves)
        })
        .unwrap()
    };
    let (c, r) = ([110.0, 110.0], 10.0);
    let mut on_circle = Vec::new();
    let mut started = false;
    for _ in 0..200_000 {
        clk.sleep(Duration::from_millis(2));
        let p = sim.toolhead();
        // The arcs begin once the toolhead reaches (100, 110) at Z 5.
        started |= (p[0] - 100.0).abs() < 1e-6 && (p[1] - 110.0).abs() < 1e-6 && p[2] > 4.999;
        if started {
            on_circle.push(p);
        }
        if runner.is_finished() {
            break;
        }
    }
    let moves = runner.join().unwrap().unwrap();
    // What was queued: the fewest chords that keep a chord of the r = 10
    // circle within 0.01 mm (written out here, not taken from the
    // constant): a chord over angle a has height r (1 - cos(a/2)), so
    // a <= 2 acos(1 - 0.01 / r); the arcs turn 1/2, 1/4, 3/4, 1 and 1/2 of
    // a turn. 214 chords plus the two G1 moves before them (at 0.02 mm it
    // would be 151).
    let a_max = 2.0 * (1.0f64 - 0.01 / r).acos();
    let chords: usize = [0.5, 0.25, 0.75, 1.0, 0.5]
        .iter()
        .map(|f| (f * std::f64::consts::TAU / a_max).ceil() as usize)
        .sum();
    assert_eq!(chords, 214);
    assert_eq!(moves, 2 + chords);
    let step = (0..2)
        .map(|i| 1.0 / m.config().steppers[i].steps_per_mm())
        .fold(0.0, f64::max);
    let worst = on_circle
        .iter()
        .map(|p| ((p[0] - c[0]).hypot(p[1] - c[1]) - r).abs())
        .fold(0.0, f64::max);
    println!(
        "{} samples, worst distance from the circle {worst:.4} mm (step {step:.4} mm)",
        on_circle.len()
    );
    assert!(on_circle.len() > 100, "{}", on_circle.len());
    // The chord height, plus the step grid: each axis is rounded to its
    // step, which moves a point by at most step * sqrt(2) / 2 (0.0088 mm)
    // off the planned path; 0.0005 mm for the planner's float rounding.
    // Measured 0.0181 mm; a doubled chord tolerance would exceed it.
    let bound = 0.01 + step * std::f64::consts::FRAC_1_SQRT_2 + 0.0005;
    assert!(worst <= bound, "worst {worst} > {bound}");
    // All the way round: samples in every quadrant around the centre.
    for (sx, sy) in [(1.0, 1.0), (-1.0, 1.0), (-1.0, -1.0), (1.0, -1.0)] {
        assert!(
            on_circle
                .iter()
                .any(|p| (p[0] - c[0]) * sx > 5.0 && (p[1] - c[1]) * sy > 5.0),
            "quadrant {sx} {sy}"
        );
    }
    // The half-turn helix ends one millimetre up, at (120, 110).
    let p = sim.toolhead();
    assert!(
        (p[0] - 120.0).abs() < 1e-9 && (p[1] - 110.0).abs() < 1e-9 && (p[2] - 6.0).abs() < 1e-9,
        "{p:?}"
    );
    m.shutdown().unwrap();
    drop(m);
    sim.stop();
}

fn job(text: &str) -> Job {
    Job::from_text(
        "arcs.gcode",
        text.to_string(),
        JobOptions {
            status_interval: Duration::from_millis(100),
            ..JobOptions::default()
        },
    )
}

/// Homed, at (17.5, 117.5, 5), M83; the arc is line 6.
const JOB_HEAD: &str = "G28\nG1 Z5 F3000\nG1 X17.5 Y117.5 F6000\nM400\nM83\n";
const ARC_LINE: usize = 6;

/// Cancel 30 s into a 63 s full circle (`G2 ... I100`, 223 chords): the
/// job stops about as fast as between G1 lines (0.72 s for the same
/// chords written as G1 lines in the review; 43 s before arcs were
/// stepped by the job runner), the chords not yet queued are dropped, and
/// the interpreter's E is the share of the chords that were queued.
#[test]
fn cancel_mid_arc_stops_as_fast_as_between_lines() {
    let (sim, m) = bring_up(21);
    let m = Arc::new(m);
    let prog = format!("{JOB_HEAD}G2 X17.5 Y117.5 I100 J0 E10 F600\nG1 X50 Y50 F6000\n");
    let n = kiseki_gcode::arc::plan(
        [17.5, 117.5],
        [17.5, 117.5],
        kiseki_gcode::arc::Centre::Offset(100.0, 0.0),
        true,
    )
    .unwrap()
    .points
    .len();
    let j = job(&prog);
    let h = j.handle();
    let clk = m.clock().clone();
    let asked = Arc::new(Mutex::new(None));
    let canceller = {
        let (clk2, asked) = (clk.clone(), asked.clone());
        clk.spawn("canceller", move || {
            clk2.sleep(Duration::from_secs(30));
            *asked.lock().unwrap() = Some(clk2.now());
            h.cancel();
        })
        .unwrap()
    };
    let r = j.run(&m, |_| {});
    let end = clk.now();
    canceller.join().unwrap();
    let latency = end.saturating_duration_since(asked.lock().unwrap().unwrap());
    println!("cancel latency {latency:?}, {} moves", r.interpreter.moves);
    assert_eq!(r.status.state, JobState::Cancelled, "{:?}", r.output);
    assert_eq!(r.status.read.lines, ARC_LINE);
    assert!(latency < Duration::from_millis(1500), "{latency:?}");
    // Two G1 moves before the arc; part of the arc's chords after them.
    let k = r.interpreter.moves - 2;
    assert!(0 < k && k < n, "{k} of {n} chords");
    // Equal chords: each carries 10 / n of E.
    let want = 10.0 * k as f64 / n as f64;
    assert!(
        (r.interpreter.e - want).abs() < 1e-9,
        "{} vs {want}",
        r.interpreter.e
    );
    assert_eq!(m.state(), kiseki_machine::State::Ready);
    m.shutdown().unwrap();
    drop(m);
    sim.stop();
}

/// A half circle of radius 30 at F300 (about 19 s): `pause` 4 s into it
/// pauses mid-arc, `resume` 2 s later runs the rest of the same arc, and
/// the motors, the G-code E (exactly the commanded 7.5) and the move
/// count end where the unpaused run ends.
#[test]
fn pause_mid_arc_resumes_the_rest_of_it() {
    let prog = format!("{JOB_HEAD}G2 X77.5 Y117.5 I30 J0 E7.5 F300\nG1 X50 Y50 F6000\n");
    let motors = |m: &Machine, sim: &SimPrinter| {
        let host: Vec<i64> = m.position().motors.iter().map(|x| x.usteps).collect();
        assert_eq!(sim.motor_steps(), host);
        host
    };
    let (sim, m) = bring_up(22);
    let plain = job(&prog).run(&m, |_| {});
    assert_eq!(plain.status.state, JobState::Done, "{:?}", plain.output);
    assert_eq!(plain.interpreter.e, 7.5);
    let want = motors(&m, &sim);
    m.shutdown().unwrap();
    drop(m);
    sim.stop();

    let (sim, m) = bring_up(22);
    let j = job(&prog);
    let h = j.handle();
    let clk = m.clock().clone();
    let mut in_arc = None;
    let mut asked = false;
    let mut at_pause = None;
    let r = j.run(&m, |s: &JobStatus| {
        if s.state == JobState::Running && s.read.lines == ARC_LINE && !asked {
            let t0 = *in_arc.get_or_insert(clk.now());
            if clk.elapsed(t0) >= Duration::from_secs(4) {
                asked = true;
                h.pause();
            }
        }
        if s.state == JobState::Paused {
            at_pause.get_or_insert(sim.toolhead());
            if s.paused >= Duration::from_secs(2) {
                h.resume();
            }
        }
    });
    assert_eq!(r.status.state, JobState::Done, "{:?}", r.output);
    // Paused on the arc, well short of its end (77.5, 117.5).
    let p = at_pause.expect("never paused");
    println!("paused at {p:?}");
    assert!((p[0] - 77.5).hypot(p[1] - 117.5) > 5.0, "{p:?}");
    assert!(
        ((p[0] - 47.5).hypot(p[1] - 117.5) - 30.0).abs() < 0.05,
        "{p:?}"
    );
    assert!(r.status.paused >= Duration::from_secs(2));
    assert_eq!(motors(&m, &sim), want);
    assert_eq!(r.interpreter.e, 7.5);
    assert_eq!(r.interpreter.moves, plain.interpreter.moves);
    m.shutdown().unwrap();
    drop(m);
    sim.stop();
}

/// Console lines given while an arc is queued run between its chords:
/// `M114` is answered within half a second with a point on the arc, and
/// a `SET_GCODE_OFFSET Z=0.2` waits for the next line (the arc keeps the
/// offset it began with: the queued Z stays 5 to its end), which then
/// carries it.
#[test]
fn console_lines_are_served_between_chords() {
    let prog = format!("{JOB_HEAD}G2 X77.5 Y117.5 I30 J0 E7.5 F300\nG1 X50 Y50 F6000\n");
    let (sim, m) = bring_up(23);
    let j = job(&prog);
    let h = j.handle();
    let clk = m.clock().clone();
    let mut in_arc = None;
    let mut asked = None;
    let replies = Arc::new(Mutex::new(Vec::new()));
    let r = j.run(&m, |s: &JobStatus| {
        if s.read.lines != ARC_LINE {
            return;
        }
        // The arc keeps the offset it began with.
        assert_eq!(m.queued_pose().unwrap()[2], 5.0);
        let t0 = *in_arc.get_or_insert(clk.now());
        if asked.is_none() && clk.elapsed(t0) >= Duration::from_secs(4) {
            asked = Some(clk.now());
            for line in ["M114", "SET_GCODE_OFFSET Z=0.2"] {
                let (replies, clk) = (replies.clone(), clk.clone());
                h.inject(
                    line,
                    Box::new(move |r| replies.lock().unwrap().push((clk.now(), r))),
                );
            }
        }
    });
    assert_eq!(r.status.state, JobState::Done, "{:?}", r.output);
    let asked = asked.expect("never asked");
    let replies = replies.lock().unwrap();
    assert_eq!(replies.len(), 2);
    let (t, m114) = &replies[0];
    let latency = t.saturating_duration_since(asked);
    let m114 = m114.as_ref().unwrap().join("\n");
    println!("M114 after {latency:?}: {m114}");
    assert!(latency < Duration::from_millis(500), "{latency:?}");
    assert!(replies[1].1.is_ok(), "{:?}", replies[1].1);
    let x: f64 = m114
        .split_whitespace()
        .find_map(|w| w.strip_prefix("X:"))
        .unwrap()
        .parse()
        .unwrap();
    assert!(20.0 < x && x < 75.0, "{m114}");
    // The line after the arc carried the change.
    let p = sim.toolhead();
    assert!((p[2] - 5.2).abs() < 1e-9, "{p:?}");
    m.shutdown().unwrap();
    drop(m);
    sim.stop();
}

/// Allows this many extruding moves, then refuses (a hotend reading that
/// dips below `min-extrude-temp` partway through an arc).
struct AllowN(AtomicUsize);

impl kiseki_machine::ExtrusionGuard for AllowN {
    fn may_extrude(&self) -> Result<(), String> {
        let left = self.0.load(Ordering::SeqCst);
        if left == 0 {
            return Err("test guard: too cold".into());
        }
        self.0.store(left - 1, Ordering::SeqCst);
        Ok(())
    }
}

/// The machine refuses a chord after the first (its checks run again on
/// every chord): the chords before it stay queued, the position, E and
/// move count are where they reached, and F is the line's F (the queued
/// chords ran at it). A refusal of the first chord changes nothing, F
/// included.
#[test]
fn a_later_chord_refusal_leaves_what_was_queued() {
    let (sim, m) = bring_up(24);
    let mut it = Interpreter::default();
    run(
        &mut it,
        &m,
        "G28\nG1 Z2 F600\nG1 X100 Y100 F3000\nM83\nG92 E0\nM400\n",
    );
    let ch = kiseki_gcode::arc::plan(
        [100.0, 100.0],
        [120.0, 100.0],
        kiseki_gcode::arc::Centre::Offset(10.0, 0.0),
        true,
    )
    .unwrap();
    let n = ch.points.len();
    // First chord refused: nothing changes.
    m.set_extrusion_guard(Arc::new(AllowN(AtomicUsize::new(0))));
    let before = state(&it, &m);
    assert!(it.run_line(&m, "G2 X120 Y100 I10 J0 E4 F1234", 1).is_err());
    assert_eq!(state(&it, &m), before);
    // The sixth chord refused.
    let k = 5;
    m.set_extrusion_guard(Arc::new(AllowN(AtomicUsize::new(k))));
    let moves = it.moves;
    match it.run_line(&m, "G2 X120 Y100 I10 J0 E4 F1234", 2) {
        Err(GcodeError::Machine { source, .. }) => {
            assert!(source.to_string().contains("too cold"), "{source}");
        }
        r => panic!("{r:?}"),
    }
    assert_eq!(it.moves - moves, k);
    let q = m.queued_pose().unwrap();
    assert_eq!([q[0], q[1]], ch.points[k - 1]);
    // Equal chords: each carries 4 / n of E.
    let want = 4.0 * k as f64 / n as f64;
    assert!((it.e - want).abs() < 1e-12, "{} vs {want}", it.e);
    assert!((q[3] - before.0[3] - want).abs() < 1e-9);
    assert_eq!(it.feed, 1234.0);
    // The next line goes on from there.
    m.set_extrusion_guard(Arc::new(kiseki_machine::AllowExtrusion));
    run(&mut it, &m, "G1 X100 Y100 E1\nM400\n");
    assert!((it.e - want - 1.0).abs() < 1e-12);
    m.shutdown().unwrap();
    drop(m);
    sim.stop();
}
