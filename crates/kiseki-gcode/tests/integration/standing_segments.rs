// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A motor's segments while it stands (moves that do not turn it, dwells)
//! belong to no move: the queue-time budget's learned densities stay at
//! what a move costs over a long print, so a layer change takes as long at
//! the last layer as at the first (`docs/host-architecture.md`, "Segment
//! rate limits").
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_gcode::Interpreter;
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::{Machine, MachineOptions, QueueOptions, State};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn config() -> PrinterConfig {
    let r = root();
    let mut c = kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            r.join("configs/printers/sovol-zero.kdl"),
            &LoadOptions {
                board_dirs: vec![r.join("configs/boards")],
                include_dirs: vec![r.join("configs")],
                ..Default::default()
            },
        )
        .unwrap(),
    );
    if let Some(e) = c.extruder_mut() {
        e.allow_cold = true;
    }
    c
}

const LAYERS: usize = 10;

/// `LAYERS` layers of about 14 s each: a 0.2 mm Z move, 60 dense extruding
/// moves of 0.5 mm around a 7.5 mm square, a travel without extrusion, a
/// 2 s dwell and four slow 30 mm perimeters. Z stands through all but its
/// own move, the extruder through the travel, the dwell and the perimeters.
fn layers() -> String {
    let mut g = String::from("G90\nM83\nG1 X60 Y60 Z1 F6000\n");
    for layer in 0..LAYERS {
        writeln!(g, "G1 Z{:.2} F600", 1.0 + 0.2 * (layer + 1) as f64).unwrap();
        for k in 0..60 {
            let s = 0.5 * f64::from(k % 15 + 1);
            let (x, y) = match k / 15 {
                0 => (60.0 + s, 60.0),
                1 => (67.5, 60.0 + s),
                2 => (67.5 - s, 67.5),
                _ => (60.0, 67.5 - s),
            };
            writeln!(g, "G1 X{x:.3} Y{y:.3} E0.02 F6000").unwrap();
        }
        g.push_str("G1 X90 Y90 F9000\nG4 P2000\n");
        g.push_str("G1 X60 Y90 F600\nG1 X60 Y60\nG1 X90 Y60\nG1 X90 Y90\nG1 X60 Y60 F9000\n");
    }
    g
}

struct Outcome {
    /// Run duration of each Z move, s.
    z_moves: Vec<f64>,
    /// Per motor: from rest, cornered, smooth, all moves.
    densities: Vec<[f64; 4]>,
    /// Per device: queue depth.
    depths: Vec<u32>,
}

fn run(depth: Option<usize>) -> Outcome {
    let cfg = config();
    let (sim, links) = SimPrinter::spawn(
        &cfg,
        &SimOptions {
            clock: Some(kiseki_time::World::new(11)),
            start: Some([75.0, 75.0, 10.0]),
            queue_depth: depth,
            can_bus: true,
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
                min_queue_time: Duration::from_millis(100),
                ..QueueOptions::default()
            },
            ..MachineOptions::default()
        },
    )
    .unwrap();
    m.enable().unwrap();
    let depths = m
        .telemetry_hello("test", Duration::from_secs(1))
        .devices
        .iter()
        .map(|d| d.queue_depth)
        .collect();
    let mut it = Interpreter::default();
    it.run_line(&m, "G28", 0).unwrap();
    let _ = m.take_captured_moves();
    for (n, line) in layers().lines().enumerate() {
        it.run_line(&m, line, n + 1).unwrap();
    }
    m.wait_idle().unwrap();
    assert_eq!(m.state(), State::Ready);
    let caps = m.take_captured_moves();
    let z_moves = caps
        .windows(2)
        .filter(|w| (w[1].end[2] - w[0].end[2]).abs() > 1e-6)
        .map(|w| w[1].run_duration)
        .collect();
    let out = Outcome {
        z_moves,
        densities: m.seg_densities(),
        depths,
    };
    let _ = m.shutdown();
    sim.stop();
    out
}

/// Over `LAYERS` layers, at the simulated Zero's own depths (main board
/// 127, F103 toolhead 64) and with every device at 64: every Z move takes
/// what the first takes, and no motor's learned density in any class grows
/// past a handful of segments per move (before standing segments were
/// excluded, Z's grew towards one layer's standing segments, about 100,
/// and the layer change slowed down layer after layer).
#[test]
fn standing_segments_do_not_grow_the_learned_densities() {
    for (name, depth, want_depths) in [
        ("own depths", None, [127, 64]),
        ("depth 64", Some(64), [64, 64]),
    ] {
        let o = run(depth);
        println!(
            "{name}: Z moves {:?} ms",
            o.z_moves
                .iter()
                .map(|t| (t * 1e4).round() / 10.0)
                .collect::<Vec<_>>()
        );
        for (i, d) in o.densities.iter().enumerate() {
            println!(
                "    motor {i}: from rest {:.2} cornered {:.2} smooth {:.2} all {:.2}",
                d[0], d[1], d[2], d[3]
            );
        }
        assert_eq!(o.depths, want_depths, "{name}: device queue depths");
        assert_eq!(o.z_moves.len(), LAYERS, "{name}: Z moves");
        let first = o.z_moves[0];
        for (n, t) in o.z_moves.iter().enumerate() {
            assert!(
                (t / first - 1.0).abs() < 0.01,
                "{name}: Z move of layer {} took {:.1} ms, the first {:.1} ms",
                n + 1,
                t * 1e3,
                first * 1e3
            );
        }
        for (i, d) in o.densities.iter().enumerate() {
            for (c, v) in d.iter().enumerate() {
                assert!(*v < 6.0, "{name}: motor {i} class {c} density {v:.2}");
            }
        }
    }
}
