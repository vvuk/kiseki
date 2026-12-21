// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The step generation comparison file (`data/test-data/stepgen-compare.gcode`)
//! on the simulated Sovol Zero at 1000 mm/s and 40 000 mm/s^2
//! (`configs/sim/stepgen-compare.kdl`), in virtual time: the queue-time
//! segment budget lets isolated short moves run at their trapezoid and
//! circles of short chords near the speed the cornering rule allows,
//! while the devices keep the queue-time guarantee over the whole file
//! (`docs/host-architecture.md`, "Segment rate limits").
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_gcode::Interpreter;
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::{Machine, MachineOptions, QueueOptions, State};
use std::path::{Path, PathBuf};
use std::time::Duration;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn config() -> PrinterConfig {
    let r = root();
    kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            r.join("configs/sim/stepgen-compare.kdl"),
            &LoadOptions {
                board_dirs: vec![r.join("configs/boards")],
                include_dirs: vec![r.join("configs")],
                ..Default::default()
            },
        )
        .unwrap(),
    )
}

/// Consecutive moves between two dwells, with the comment above them.
#[derive(Debug, Clone)]
pub(super) struct Group {
    pub(super) label: String,
    pub(super) moves: usize,
    /// Planned duration of its moves, s.
    pub(super) duration: f64,
}

pub(super) struct Outcome {
    pub(super) groups: Vec<Group>,
    pub(super) min_buffered: Vec<f64>,
    pub(super) below_guarantee: Vec<f64>,
}

/// Run the whole file (after G28) with `min_queue_time` and the simulated
/// devices' queue depth `depth` (`None`: the simulator's default).
pub(super) fn run(min_queue_time: Duration, depth: Option<usize>) -> Outcome {
    let cfg = config();
    let (sim, links) = SimPrinter::spawn(
        &cfg,
        &SimOptions {
            clock: Some(kiseki_time::World::new(11)),
            start: Some([75.0, 75.0, 10.0]),
            queue_depth: depth,
            ..SimOptions::default()
        },
    )
    .unwrap();
    let m = Machine::start(
        cfg.clone(),
        links,
        MachineOptions {
            queue: QueueOptions {
                capture: true,
                min_queue_time,
                ..QueueOptions::default()
            },
            ..MachineOptions::default()
        },
    )
    .unwrap();
    m.enable().unwrap();
    let text =
        std::fs::read_to_string(root().join("data/test-data/stepgen-compare.gcode")).unwrap();
    let mut it = Interpreter::default();
    it.run_line(&m, "G28", 0).unwrap();
    let _ = m.take_captured_moves();
    let before = m.motion_stats();
    // Per group: label and its moves' indices in queue order.
    let mut groups: Vec<(String, usize, usize)> = Vec::new();
    let mut label = String::new();
    let mut open = false;
    let mut queued = 0usize;
    for (n, line) in text.lines().enumerate() {
        let l = line.trim();
        if let Some(c) = l.strip_prefix(';') {
            label = c.trim().to_string();
            continue;
        }
        let p0 = m.queued_pose().unwrap();
        it.run_line(&m, l, n + 1).unwrap();
        if l.starts_with("G4") {
            open = false;
        } else if m.queued_pose().unwrap() != p0 {
            if !open {
                groups.push((label.clone(), queued, 0));
                open = true;
            }
            if let Some(g) = groups.last_mut() {
                g.2 += 1;
            }
            queued += 1;
        }
    }
    m.wait_idle().unwrap();
    assert_eq!(m.state(), State::Ready);
    let st = m.motion_stats();
    let caps = m.take_captured_moves();
    assert_eq!(caps.len(), queued, "one captured move per queued move");
    let out = Outcome {
        groups: groups
            .into_iter()
            .map(|(label, first, moves)| Group {
                label,
                moves,
                duration: caps[first..first + moves]
                    .iter()
                    .map(|c| c.run_duration)
                    .sum(),
            })
            .collect(),
        min_buffered: st.min_buffered.clone(),
        below_guarantee: st
            .below_guarantee
            .iter()
            .zip(before.below_guarantee.iter().chain(std::iter::repeat(&0.0)))
            .map(|(a, b)| a - b)
            .collect(),
    };
    let _ = m.shutdown();
    sim.stop();
    out
}

/// Least queued motion asserted over this file at the full queue depth, s.
/// 100 ms is the planner's target, not a bound: its segment counts are
/// predicted up to 2 s before the moves are committed (a stretch unlike
/// the last can briefly exceed them) and a belt's density peaks locally
/// around a circle (near its reversals), which an average per motor does
/// not see. Without any limit the file keeps 93.8 ms.
const MIN_QUEUED_FULL_DEPTH: f64 = 0.090;

/// The circles taken slowly enough that cornering, not the segment rate,
/// sets their time (label, two turns as a 40 000 mm/s^2 planner with 5 mm/s
/// square corners runs them, s; the same file on the real printer under
/// another firmware took the same).
const SLOW_CIRCLES: [(&str, f64); 3] = [
    ("circle radius 2.5 mm, 72 segments per turn, 50 mm/s", 0.63),
    ("circle radius 10 mm, 180 segments per turn, 150 mm/s", 0.84),
    ("circle radius 30 mm, 360 segments per turn, 300 mm/s", 1.26),
];

/// Each circle's time under the per-move segment-rate rule the budget
/// replaced (64-segment queues, a 5-segment floor per cornered move), s:
/// at full depth no circle may be slower.
const PER_MOVE_RULE: [(&str, f64); 6] = [
    ("circle radius 2.5 mm, 72 segments per turn, 50 mm/s", 1.855),
    (
        "circle radius 2.5 mm, 72 segments per turn, 200 mm/s",
        0.651,
    ),
    (
        "circle radius 10 mm, 180 segments per turn, 150 mm/s",
        0.855,
    ),
    (
        "circle radius 10 mm, 180 segments per turn, 500 mm/s",
        0.903,
    ),
    (
        "circle radius 30 mm, 360 segments per turn, 300 mm/s",
        1.535,
    ),
    (
        "circle radius 30 mm, 360 segments per turn, 1000 mm/s",
        1.374,
    ),
];

/// The circle of `label` (its two turns, not the move to its start).
fn circle(o: &Outcome, label: &str) -> f64 {
    let g: Vec<&Group> = o
        .groups
        .iter()
        .filter(|g| g.label == label && g.moves > 100)
        .collect();
    assert_eq!(g.len(), 1, "{label}");
    g[0].duration
}

/// Every isolated rest-to-rest move (the ramp section along X and +45 at
/// 0.1, 0.5, 2, 5, 10 and 20 mm, and the 1 mm sync moves) runs at the
/// duration it has without any segment-rate limit (its trapezoid), to 1 %.
fn isolated_moves_at_their_trapezoid(off: &Outcome, on: &Outcome, name: &str) {
    let mut n = 0;
    for (a, b) in off.groups.iter().zip(on.groups.iter()) {
        assert_eq!(a.label, b.label);
        if a.label.starts_with("ramp") || a.label.starts_with("three 1 mm") {
            assert!(
                b.duration <= a.duration * 1.01,
                "{name}: {} took {:.5} s, {:.5} s without a limit",
                a.label,
                b.duration,
                a.duration
            );
            n += 1;
        }
    }
    assert_eq!(n, 42, "isolated moves found");
}

/// The file at both firmware queue depths against a run without any
/// segment-rate limit: isolated moves at their trapezoid at both; at the
/// full depth (127) the slow circles at their cornering-limited time, no
/// circle slower than under the per-move rule, and the least queued
/// motion at or above `MIN_QUEUED_FULL_DEPTH`. Depth 64 (charged
/// cautiously) is reported, its circles and least queued motion printed.
#[test]
fn stepgen_compare_on_the_simulated_zero() {
    let off = run(Duration::ZERO, None);
    let d64 = run(Duration::from_millis(100), Some(64));
    let d127 = run(Duration::from_millis(100), None);
    for (label, _) in PER_MOVE_RULE {
        println!(
            "{label:<55} unlimited {:.3} s, depth 64 {:.3} s, depth 127 {:.3} s",
            circle(&off, label),
            circle(&d64, label),
            circle(&d127, label)
        );
    }
    for (name, o) in [
        ("unlimited", &off),
        ("depth 64", &d64),
        ("depth 127", &d127),
    ] {
        println!(
            "{name}: least queued {:?} ms, below the guarantee {:?} s",
            o.min_buffered
                .iter()
                .map(|b| (b * 1e4).round() / 10.0)
                .collect::<Vec<_>>(),
            o.below_guarantee
        );
    }
    isolated_moves_at_their_trapezoid(&off, &d127, "depth 127");
    isolated_moves_at_their_trapezoid(&off, &d64, "depth 64");
    for (label, want) in SLOW_CIRCLES {
        let t = circle(&d127, label);
        assert!(
            (t / want - 1.0).abs() < 0.03,
            "{label}: {t:.3} s, want {want}"
        );
    }
    for (label, old) in PER_MOVE_RULE {
        let t = circle(&d127, label);
        assert!(t <= old, "{label}: {t:.3} s, slower than {old}");
    }
    for b in &d127.min_buffered {
        assert!(*b >= MIN_QUEUED_FULL_DEPTH, "least queued {b} s");
    }
}
