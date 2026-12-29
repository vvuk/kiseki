// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! K-826: with the planner full, the job runner waits for queue room in
//! short steps (`Machine::wait_queue_room`) instead of inside
//! `queue_move`, so cancel, pause and console lines are acted on within
//! about 100 ms between file lines, not when the queue takes the next
//! move. On the simulated Ender 3 in virtual time.
//!
//! The file of slow moves: six 100 mm moves at 10 mm/s, 10 s each, from
//! about 1.1 s. At 5 s the first runs, the next ones fill the queue and
//! the runner waits for room. Before the change it sat inside
//! `queue_move` until about 10.9 s (K-819 review, finding 2).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_gcode::Interpreter;
use kiseki_gcode::job::{InjectError, Job, JobOptions, JobState, JobStatus};
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::{Machine, MachineOptions, QueueOptions, State};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const MANY: &str = "G1 X50 Y50 F6000\nG1 X150 F600\nG1 X50 F600\nG1 X150 F600\n\
                    G1 X50 F600\nG1 X150 F600\nG1 X50 F600\n";

/// What a request 5 s in may take before it is acted on: one [`POLL`]
/// step of the runner plus the status refresh.
const PROMPT: Duration = Duration::from_millis(5300);

fn config() -> PrinterConfig {
    kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../configs/printers/ender3-skr-mini-test-fixture.kdl"),
            &LoadOptions {
                board_dirs: Vec::new(),
                ..Default::default()
            },
        )
        .unwrap(),
    )
}

fn bring_up(seed: u64, capture: bool) -> (SimPrinter, Machine) {
    let cfg = config();
    let (sim, links) = SimPrinter::spawn(
        &cfg,
        &SimOptions {
            clock: Some(kiseki_time::World::new(seed)),
            start: Some([30.0, 30.0, 4.0]),
            ..SimOptions::default()
        },
    )
    .unwrap();
    let m = Machine::start(
        cfg,
        links,
        MachineOptions {
            queue: QueueOptions {
                capture,
                ..QueueOptions::default()
            },
            ..MachineOptions::default()
        },
    )
    .unwrap();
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
        "room.gcode",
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
        .spawn("room-test", move || {
            clk.sleep(after);
            f();
        })
        .unwrap()
}

/// A cancel 5 s in, while the runner waits for room for the third move,
/// goes Cancelling within about 100 ms (was: about 10.9 s), and the move
/// under way is the last one that runs (it is committed whole, K-825):
/// the job ends about 11 s in, at X150 (was: about 21 s, back at X50).
#[test]
fn a_cancel_while_the_planner_is_full_is_acted_on_within_100_ms() {
    let (sim, m) = bring_up(91, false);
    let clk = m.clock().clone();
    let j = job(MANY);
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
    let at = cancelling_at.expect("never Cancelling");
    assert!(at < PROMPT, "the cancel at 5 s was acted on only at {at:?}");
    assert!(took < Duration::from_secs(13), "ended only at {took:?}");
    assert_eq!(m.state(), State::Ready);
    let p = sim.toolhead();
    assert!((p[0] - 150.0).abs() < 0.01, "{p:?}");
    down(m, sim);
}

/// A pause 5 s in goes Pausing within about 100 ms (was: about 10.9 s),
/// before the last line is read. The motion already queued runs out
/// first (the move under way and the ones the queue took, up to about
/// 51 s; was: all six, 61 s). Resume prints the rest: Done, at the
/// file's end.
#[test]
fn a_pause_while_the_planner_is_full_is_acted_on_within_100_ms() {
    let (sim, m) = bring_up(92, false);
    let clk = m.clock().clone();
    let j = job(MANY);
    let h = j.handle();
    let t0 = clk.now();
    let pause = later(&m, Duration::from_secs(5), {
        let h = h.clone();
        move || h.pause()
    });
    let (mut pausing_at, mut paused_at, mut read_paused) = (None, None, 0);
    let r = j.run(&m, |s: &JobStatus| {
        if s.state == JobState::Pausing && pausing_at.is_none() {
            pausing_at = Some(clk.elapsed(t0));
        }
        if s.state == JobState::Paused && paused_at.is_none() {
            paused_at = Some(clk.elapsed(t0));
            read_paused = s.read.lines;
            h.resume();
        }
    });
    pause.join().unwrap();
    assert_eq!(r.status.state, JobState::Done, "{:?}", r.output);
    let at = pausing_at.expect("never Pausing");
    assert!(at < PROMPT, "the pause at 5 s was seen only at {at:?}");
    let paused = paused_at.expect("never Paused");
    assert!(
        paused < Duration::from_secs(55),
        "Paused only at {paused:?}"
    );
    assert_eq!(read_paused, 6, "the last line was read before the pause");
    assert_eq!(r.status.read.lines, 7);
    let p = sim.toolhead();
    assert!((p[0] - 50.0).abs() < 0.01, "{p:?}");
    down(m, sim);
}

/// A console line given 5 s in is run and answered within about 100 ms
/// (was: about 10.9 s), and the job prints on to its end.
#[test]
fn a_console_line_while_the_planner_is_full_is_served_within_100_ms() {
    let (sim, m) = bring_up(93, false);
    let clk = m.clock().clone();
    let j = job(MANY);
    let h = j.handle();
    let t0 = clk.now();
    type Answer = (Duration, Result<Vec<String>, InjectError>);
    let answer: Arc<Mutex<Option<Answer>>> = Arc::new(Mutex::new(None));
    let give = later(&m, Duration::from_secs(5), {
        let (a, clk) = (answer.clone(), clk.clone());
        move || {
            h.inject(
                "M114",
                Box::new(move |r| *a.lock().unwrap() = Some((clk.elapsed(t0), r))),
            );
        }
    });
    let r = j.run(&m, |_| {});
    give.join().unwrap();
    assert_eq!(r.status.state, JobState::Done, "{:?}", r.output);
    let (at, res) = answer.lock().unwrap().take().expect("no answer");
    assert!(res.is_ok(), "{res:?}");
    assert!(at < PROMPT, "answered only at {at:?}");
    down(m, sim);
}

/// A file without `;LAYER:` comments: the layers are found by Z, at the
/// first extruding move of each (`z_layer`). Short extrusions (one queue
/// item each, no 1 s pieces) behind 10 s travels, so the layer's first
/// extrusion is queued with the planner full.
const Z_LAYERS: &str = "M83\nG1 X50 Y50 Z0.3 F6000\nG1 X51 E0.05 F600\nG1 X150 F600\n\
                        G1 X50 Z0.6 F600\nG1 X52 E0.1 F600\nG1 X150 F600\n\
                        G1 X50 Z0.9 F600\nG1 X52 E0.1 F600\nG1 X60 F600\n";

/// A request made on a job's handle.
type Act = fn(&kiseki_gcode::job::JobHandle);

/// Run [`Z_LAYERS`] at 210 °C, with `act` on the job's handle at `at`.
/// Returns the job's end state, the longest time between two status
/// reports while running and when each state was first reported.
fn z_layers_job(
    seed: u64,
    act: Option<(Duration, Act)>,
) -> (JobState, Duration, Vec<(JobState, Duration)>) {
    let (sim, m) = bring_up(seed, false);
    Interpreter::default()
        .run(&m, "M109 S210\n".as_bytes(), |_| {})
        .unwrap();
    let clk = m.clock().clone();
    let j = job(Z_LAYERS);
    let h = j.handle();
    let t0 = clk.now();
    let th = act.map(|(at, f)| {
        let h = h.clone();
        later(&m, at, move || f(&h))
    });
    let (mut last, mut gap, mut seen) = (None::<Duration>, Duration::ZERO, Vec::new());
    let r = j.run(&m, |s: &JobStatus| {
        let now = clk.elapsed(t0);
        if s.state == JobState::Running
            && let Some(l) = last
        {
            gap = gap.max(now - l);
        }
        last = Some(now);
        if !seen.iter().any(|(st, _)| *st == s.state) {
            seen.push((s.state.clone(), now));
        }
        if s.state == JobState::Paused {
            h.resume();
        }
    });
    if let Some(th) = th {
        th.join().unwrap();
    }
    if r.status.state == JobState::Done {
        assert_eq!(r.status.read.layer, Some(3), "{:?}", r.output);
    }
    down(m, sim);
    (r.status.state, gap, seen)
}

/// The layer marks of a file without layer comments wait for room like
/// every mark: the runner reports its status every 100 ms or so all
/// through the job, so it is never inside a queue call for long (it was:
/// the second layer's mark, queued right behind that layer's first
/// extrusion, sat in the queue from about 10.9 s to 20.9 s; review
/// finding 2).
#[test]
fn layer_marks_found_by_z_wait_for_room() {
    let (state, gap, _) = z_layers_job(96, None);
    assert_eq!(state, JobState::Done);
    assert!(gap < Duration::from_millis(400), "no status for {gap:?}");
}

/// A cancel and a pause 15 s in, while the second layer (found by Z)
/// waits for room for its mark, are acted on within about 100 ms (was:
/// at about 20.9 s).
#[test]
fn a_cancel_or_pause_at_a_layer_found_by_z_is_acted_on_within_100_ms() {
    let at = Duration::from_secs(15);
    let cancel = z_layers_job(97, Some((at, |h| h.cancel())));
    let pause = z_layers_job(98, Some((at, |h| h.pause())));
    for ((end, _, seen), want, end_want) in [
        (cancel, JobState::Cancelling, JobState::Cancelled),
        (pause, JobState::Pausing, JobState::Done),
    ] {
        assert_eq!(end, end_want, "{seen:?}");
        let t = seen
            .iter()
            .find(|(s, _)| *s == want)
            .map(|(_, t)| *t)
            .expect("never seen");
        assert!(
            t < at + Duration::from_millis(300),
            "{want:?} only at {t:?}, asked at {at:?}"
        );
    }
}

/// The planner output of an uninterrupted job is what it was before the
/// runner waited for room (recorded on `zovvzrtq`, the K-826 base, with
/// the runner blocking inside `queue_move`): every committed trapezoid
/// and every wire segment, by digest. The file keeps the planner full
/// (slow moves), then streams short fast moves, an arc, a dwell, an
/// `M400`, more than [`kiseki_gcode::job::MARK_EVERY_LINES`] lines (the
/// executed marks are queued too) and a speed factor change. In virtual
/// time no other thread runs while the runner parses, so this shows the
/// same items and the same planning, not real-time equivalence; it
/// catches a change to the room rule or to what is pushed.
#[test]
fn an_uninterrupted_job_plans_the_same_segments() {
    let (sim, m) = bring_up(95, true);
    m.take_captured_moves();
    m.take_captured_segments();
    let mut text = String::from("G1 X50 Y50 F6000\nG1 X150 F1200\nG1 X60 F1200\nM220 S80\n");
    for i in 0..40 {
        let x = 60.0 + f64::from(i % 10) * 3.0;
        let y = 50.0 + f64::from(i / 10) * 2.5;
        text.push_str(&format!("G1 X{x} Y{y} F9000\n"));
    }
    text.push_str("G2 X117 Y57.5 I15 J0 F3000\nG4 P400\nG1 X100 Y100 F1200\nM400\n");
    text.push_str("M220 S100\nG3 X60 Y100 R25 F6000\nG1 X150 Y60 F2400\n");
    let r = job(&text).run(&m, |_| {});
    assert_eq!(r.status.state, JobState::Done, "{:?}", r.output);
    let ms = m.take_captured_moves();
    let segs = m.take_captured_segments();
    let dm = (
        ms.len(),
        fnv(ms.iter().flat_map(|m| format!("{m:?}").into_bytes())),
    );
    let ds = (
        segs.len(),
        fnv(segs.iter().flat_map(|s| format!("{s:?}").into_bytes())),
    );
    println!("moves {dm:?} segments {ds:?}");
    assert_eq!(dm, JOB_MOVES_DIGEST, "committed trapezoids changed");
    assert_eq!(ds, JOB_SEGMENTS_DIGEST, "wire segments changed");
    down(m, sim);
}

/// [`an_uninterrupted_job_plans_the_same_segments`]: the committed
/// trapezoids, (moves, FNV-1a of their debug text). Recorded on the base
/// (runner inside `queue_move`), identical with the room wait.
/// Re-recorded for K-1215: the queue-time segment budget replaces the
/// per-move segment-rate limit (and the simulated devices advertise 127
/// segments per motor), so some moves' speed limits (`v_max`) changed
/// without changing the motion, and the digested text includes the
/// trapezoid's new `run_duration` field; same moves.
const JOB_MOVES_DIGEST: (usize, u64) = (121, 0x0cf9_b793_25c6_d554);
/// The same job's wire segments, in order: (segments, digest).
/// Re-recorded for motor groups (K-841): bring-up's `kiseki/motor-group/get`
/// is one more round trip per device, which shifts later requests in
/// virtual time; with it answered locally the digest is the earlier
/// `0xb51d_9ed2_5318_56aa`. Again for K-1203: Z homing's move to its
/// `xy-position` runs at the X/Y homing speed, which shifts later requests
/// in virtual time the same way (the trapezoids are unchanged). Again for
/// the default Z hop (K-1577), the same way: the old value still comes out
/// with `hop 0`.
const JOB_SEGMENTS_DIGEST: (usize, u64) = (292, 0x97f6_3f31_dd25_48bb);

fn fnv(bytes: impl Iterator<Item = u8>) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for b in bytes {
        h = (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}
