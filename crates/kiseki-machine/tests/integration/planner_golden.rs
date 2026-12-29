// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Golden test of the planner's output. Two fixed inputs are planned on the
//! Ender-3 sim and every committed trapezoid and every wire segment is
//! pinned by digest:
//! - a dense circle (more than a full 1024-move lookahead window);
//! - a mixed job: varied chord lengths, a dwell long enough to be committed
//!   in parts (more than `DWELL_PIECE`), and print actions queued at the
//!   same print-time point, whose firing order is asserted and whose
//!   instants are pinned as well.
//!
//! The constants were recorded on `1b8eb668` (before the `VecDeque` plan,
//! the lazy window sum and the drained print actions of audit finding 15)
//! and that change left them bit-identical. Any planner drift (pull count,
//! commit timing, trapezoid rounding, action order) breaks this test. An
//! intended planner change must re-record the constants and give the reason
//! in its commit.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common;
use common::*;
use kiseki_config::PrinterConfig;
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::*;
use kiseki_proto::WireSegment;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The committed trapezoids (queued limits + run profile) of the dense
/// job, FNV-1a over their debug text: (moves, digest). Recorded on the
/// unchanged base `1b8eb668` and bit-identical after the restructure.
/// Re-recorded for K-355: a triggered move that ends with no trigger now
/// asks the sensor device for its group list before the disarm (one
/// round trip), which shifts the eddy probe's sampling against the Z
/// homing approach; the homed Z (every move's end Z) moved by 6.5 nm,
/// every other field of every move is unchanged.
/// Again for K-841: bring-up reads each device's motor groups (one round
/// trip per device), the same eddy sampling shift.
/// Again for K-1203: Z homing's move to its `xy-position` runs at the X/Y
/// homing speed, the same eddy sampling shift.
/// Again for K-1215: the queue-time segment budget replaces the per-move
/// segment-rate limit and the simulated devices advertise 127 segments
/// per motor instead of 64, so the moves' speed limits changed (the circle
/// takes 3.56 s of motion; 4.14 s at depth 64). Same move count.
/// Again for the default Z hop (K-1577), the same eddy sampling shift: the
/// old value still comes out with `hop 0`.
const MOVES_DIGEST: (u64, u64) = (3000, 0x3ac2_0e63_f57b_ddeb);
/// The wire segments sent, in order per motor: (segments, digest).
/// Re-recorded for ksk-23tv (clock samples dithered by 0 to 1 ms, a new
/// clock fit; again in its fix round: the queue's asynchronous samples at
/// their dithered instants, the fit's gap, wander and break terms): the
/// host's streaming instants moved, so the segment boundaries did; the
/// trapezoids above are unchanged. Again for K-355, as [`MOVES_DIGEST`]:
/// same segment count, the boundaries moved.
/// Again for K-841 and K-1203, as [`MOVES_DIGEST`].
/// Again for K-1215, as [`MOVES_DIGEST`]: the circle runs faster and its
/// segments merge less (518 where 169 were).
/// Again for the default Z hop (K-1577), the same eddy sampling shift: the
/// old value still comes out with `hop 0`.
const SEGMENTS_DIGEST: (usize, u64) = (519, 0xb048_821a_ade3_50f4);

fn up_capture(cfg: &PrinterConfig, so: &SimOptions) -> (Machine, SimPrinter) {
    let (sim, links) = SimPrinter::spawn(cfg, so).unwrap();
    let m = Machine::start(
        cfg.clone(),
        links,
        MachineOptions {
            queue: QueueOptions {
                capture: true,
                ..QueueOptions::default()
            },
            ..MachineOptions::default()
        },
    )
    .unwrap();
    m.set_extrusion_guard(Arc::new(AllowExtrusion));
    m.enable().unwrap();
    m.home(&[]).unwrap();
    (m, sim)
}

/// A circle of `n` chords around `(c, r)`: dense (more than a full lookahead
/// window of 1024 moves).
fn dense_circle(m: &Machine, n: usize, c: [f64; 2], r: f64, feed: f64) {
    for i in 1..=n {
        let a = 2.0 * std::f64::consts::PI * i as f64 / n as f64;
        let q = [c[0] + r * a.cos(), c[1] + r * a.sin()];
        m.queue_move([Some(q[0]), Some(q[1]), None], None, feed)
            .unwrap();
    }
}

fn fnv(bytes: impl Iterator<Item = u8>, mut h: u64) -> u64 {
    for b in bytes {
        h = (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

fn moves_digest(ms: &[CapturedMove]) -> (u64, u64) {
    let h = fnv(
        ms.iter().flat_map(|m| format!("{m:?}").into_bytes()),
        0xcbf2_9ce4_8422_2325,
    );
    (ms.len() as u64, h)
}

fn segments_digest(segs: &[(usize, WireSegment)]) -> (usize, u64) {
    let h = fnv(
        segs.iter().flat_map(|s| format!("{s:?}").into_bytes()),
        0xcbf2_9ce4_8422_2325,
    );
    (segs.len(), h)
}

fn run(test: &str) -> ((u64, u64), (usize, u64), u64) {
    let mut cfg = config("ender3-skr-mini-test-fixture.kdl");
    // Recorded before eddy Z homing's move to the `xy-position` was
    // guarded (eddy travel guard slice 2): the guard's arming shifts every
    // time after homing, so it is off here (this pins the planner).
    cfg.probing.guard.off = true;
    let so = sim_opts([100.0, 100.0, 20.0]);
    let (m, sim) = up_capture(&cfg, &so);
    m.take_captured_moves();
    m.take_captured_segments();
    dense_circle(&m, 3000, [110.0, 110.0], 60.0, 300.0);
    m.wait_idle().unwrap();
    let ms = m.take_captured_moves();
    let segs = m.take_captured_segments();
    let moves = m.motion_stats().moves;
    let dm = moves_digest(&ms);
    let ds = segments_digest(&segs);
    println!("{test}: {moves} moves, {dm:?} moves digest, {ds:?} segments digest");
    assert!(dm.0 >= 3000, "fewer captured moves than queued");
    m.shutdown().unwrap();
    sim.stop();
    (dm, ds, moves)
}

/// The mixed job's committed trapezoids: (moves, digest). Re-recorded
/// for K-355, as [`MOVES_DIGEST`].
/// Again for K-841 and K-1203, as [`MOVES_DIGEST`].
/// Again for K-1215, as [`MOVES_DIGEST`]: the job takes 13.38 s of motion.
/// Again for the default Z hop (K-1577), the same eddy sampling shift: the
/// old value still comes out with `hop 0`.
const MIXED_MOVES_DIGEST: (u64, u64) = (400, 0x3421_da3f_6cd0_5ec3);
/// The mixed job's wire segments: (segments, digest). Re-recorded for
/// ksk-23tv and K-355, as [`SEGMENTS_DIGEST`].
/// Again for K-841 and K-1203, as [`MOVES_DIGEST`].
/// Again for K-1215, as [`MIXED_MOVES_DIGEST`] (1481 segments where 1503
/// were); the action instants after the dwell moved with the moves.
/// Again for the default Z hop (K-1577), the same eddy sampling shift: the
/// old value still comes out with `hop 0`.
const MIXED_SEGMENTS_DIGEST: (usize, u64) = (1481, 0x5b41_2e33_d014_af42);
/// The mixed job's print actions in firing order, with their instants
/// (`ActionContext::at`) as nanoseconds after the first action's: digest
/// of the debug text of the log.
const MIXED_ACTIONS_DIGEST: u64 = 0x975b_2a75_674a_7b9b;

/// The labels of the mixed job's actions in the order they must fire.
const MIXED_ORDER: [&str; 8] = ["a1", "a2", "a3", "d1", "d2", "d3", "e1", "e2"];

type Log = Arc<Mutex<Vec<(&'static str, Instant)>>>;

fn action(log: &Log, label: &'static str) -> PrintAction {
    let log = log.clone();
    Box::new(move |cx| {
        log.lock().unwrap().push((label, cx.at));
        Ok(())
    })
}

/// Chords of varied length (0.1 mm to about 6 mm, cycling), a long dwell
/// that is committed in parts, and groups of print actions queued at the
/// same point (so due in the same pass): before the dwell, after it, and
/// with a lead at the end.
fn mixed_job(m: &Machine, log: &Log) {
    let lengths = [0.1, 0.4, 2.5, 0.2, 6.0, 0.15, 1.0, 3.5];
    let (mut x, mut y) = (60.0, 60.0);
    for i in 0..400usize {
        let l = lengths[i % lengths.len()];
        let a = 0.37 * i as f64;
        x += l * a.cos();
        y += l * a.sin();
        x = x.clamp(20.0, 200.0);
        y = y.clamp(20.0, 200.0);
        m.queue_move([Some(x), Some(y), None], None, 250.0).unwrap();
        if i == 150 {
            for l in ["a1", "a2", "a3"] {
                m.queue_action(Duration::ZERO, action(log, l)).unwrap();
            }
            m.queue_dwell(Duration::from_millis(1300)).unwrap();
            for l in ["d1", "d2", "d3"] {
                m.queue_action(Duration::ZERO, action(log, l)).unwrap();
            }
        }
    }
    for l in ["e1", "e2"] {
        m.queue_action(Duration::from_millis(100), action(log, l))
            .unwrap();
    }
}

fn run_mixed() -> ((u64, u64), (usize, u64), u64, Vec<&'static str>) {
    let mut cfg = config("ender3-skr-mini-test-fixture.kdl");
    // As `run`: recorded before eddy Z homing's travel was guarded.
    cfg.probing.guard.off = true;
    let so = sim_opts([100.0, 100.0, 20.0]);
    let (m, sim) = up_capture(&cfg, &so);
    m.take_captured_moves();
    m.take_captured_segments();
    let log: Log = Arc::default();
    mixed_job(&m, &log);
    m.wait_idle().unwrap();
    let ms = m.take_captured_moves();
    let segs = m.take_captured_segments();
    let dm = moves_digest(&ms);
    let ds = segments_digest(&segs);
    let log = log.lock().unwrap().clone();
    let t0 = log[0].1;
    let timed: Vec<(&str, u128)> = log
        .iter()
        .map(|(l, t)| (*l, (*t - t0).as_nanos()))
        .collect();
    let da = fnv(
        format!("{timed:?}").into_bytes().into_iter(),
        0xcbf2_9ce4_8422_2325,
    );
    println!(
        "mixed: {dm:?} moves digest, {ds:?} segments digest, actions {timed:?} digest {da:#x}"
    );
    m.shutdown().unwrap();
    sim.stop();
    (dm, ds, da, log.iter().map(|(l, _)| *l).collect())
}

/// Varied moves, a split dwell and same-point print actions plan to the
/// recorded trapezoids and segments, and the actions fire in queue order at
/// the recorded instants.
#[test]
fn mixed_job_output_and_action_order_match_the_recorded_base() {
    let (dm, ds, da, order) = run_mixed();
    assert_eq!(order, MIXED_ORDER, "print actions fired out of order");
    assert_eq!(dm, MIXED_MOVES_DIGEST, "recorded trapezoids differ");
    assert_eq!(ds, MIXED_SEGMENTS_DIGEST, "recorded wire segments differ");
    assert_eq!(da, MIXED_ACTIONS_DIGEST, "recorded action instants differ");
}

/// The same dense input planned today produces the trapezoids and segments
/// recorded on the unchanged base: the queue restructure changed nothing.
#[test]
fn dense_circle_output_is_bit_identical_to_the_recorded_base() {
    let (d0, s0, _) = run("bit-identical");
    assert_eq!(d0, MOVES_DIGEST, "recorded trapezoids differ");
    assert_eq!(s0, SEGMENTS_DIGEST, "recorded wire segments differ");
}
