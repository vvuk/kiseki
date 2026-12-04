// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `SET_VELOCITY_LIMIT` on the simulated Ender 3 (virtual time): limits
//! apply to moves queued after the command only, are capped at the
//! config, and reset at job boundaries (`docs/host-architecture.md`,
//! "Toolhead limits at run time").
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_gcode::Interpreter;
use kiseki_gcode::job::{Job, JobOptions, JobState};
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::{CapturedMove, Machine, MachineOptions, QueueOptions, ToolheadLimits};
use std::path::{Path, PathBuf};

fn config() -> PrinterConfig {
    kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../..")
                .join("configs/printers/ender3-skr-mini-test-fixture.kdl"),
            &LoadOptions {
                board_dirs: Vec::<PathBuf>::new(),
                ..Default::default()
            },
        )
        .unwrap(),
    )
}

fn up(cfg: &PrinterConfig) -> (Machine, SimPrinter) {
    let (sim, links) = SimPrinter::spawn(
        cfg,
        &SimOptions {
            clock: Some(kiseki_time::World::new(3)),
            start: Some([100.0, 100.0, 10.0]),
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
                ..QueueOptions::default()
            },
            ..MachineOptions::default()
        },
    )
    .unwrap();
    m.enable().unwrap();
    (m, sim)
}

/// Run `lines`, returning after each queued move the accel it was planned
/// with, paired with the ACCEL in force from the file.
#[test]
fn accel_applies_to_later_moves_only_and_is_capped() {
    let cfg = config();
    let ceiling = ToolheadLimits::of_config(&cfg);
    let (m, sim) = up(&cfg);
    let mut it = Interpreter::default();
    it.run_line(&m, "G28", 1).unwrap();
    it.run_line(&m, "G90", 2).unwrap();
    it.run_line(&m, "G1 Z0.3 F600", 3).unwrap();
    // Orca style: per-feature accelerations between extruding moves
    // (cold: allow-cold is not set, so travel only, E-free).
    let mut n = 4;
    let mut accels = Vec::new();
    for (i, acc) in [500.0, 1500.0, 800.0, 5000.0, 300.0].iter().enumerate() {
        let note = it
            .run_line(
                &m,
                &format!("SET_VELOCITY_LIMIT ACCEL={acc} MINIMUM_CRUISE_RATIO=0.5"),
                n,
            )
            .unwrap();
        n += 1;
        if i == 0 {
            assert!(
                note.as_deref()
                    .unwrap()
                    .contains("MINIMUM_CRUISE_RATIO ignored")
            );
        }
        if *acc > ceiling.accel {
            assert!(
                note.as_deref().unwrap().contains("ACCEL capped"),
                "cap note"
            );
        }
        let want = acc.min(ceiling.accel);
        assert_eq!(m.toolhead_limits().accel, want);
        for k in 0..4 {
            let x = 60.0 + 20.0 * f64::from(k % 2) + f64::from(i as u32);
            let y = 60.0 + 20.0 * f64::from(k / 2);
            it.run_line(&m, &format!("G1 X{x} Y{y} F12000"), n).unwrap();
            n += 1;
            let (_, a, _) = m.last_queued_limits().unwrap();
            assert!(a <= want + 1e-9, "move planned at {a}, limit {want}");
            accels.push(a);
        }
    }
    // The diagonal moves at the config ceiling would run at more than
    // 300 mm/s^2: the last block really was planned lower than the first
    // capped one.
    assert!(accels[16..].iter().all(|a| *a <= 300.0 + 1e-9));
    assert!(accels[12..16].iter().any(|a| *a > 1500.0));
    it.run_line(&m, "M400", n).unwrap();
    let _ = m.shutdown();
    sim.stop();
}

/// Every move queued keeps the limits it was planned with while later
/// commands lower and then raise the limits: each committed move (not
/// only the last queued) is checked, and the three groups ran in one
/// run, so the earlier moves were still in the lookahead window when the
/// limits changed.
#[test]
fn queued_moves_keep_their_limits() {
    let cfg = config();
    let c = ToolheadLimits::of_config(&cfg);
    let (m, sim) = up(&cfg);
    let mut it = Interpreter::default();
    it.run_line(&m, "G28", 1).unwrap();
    it.run_line(&m, "G1 X20 Y20 F6000", 2).unwrap();
    it.run_line(&m, "M400", 3).unwrap();
    m.take_captured_moves();
    let square = ["X120 Y20", "X120 Y120", "X20 Y120", "X20 Y20"];
    let mut n = 4;
    let group = |it: &mut Interpreter, n: &mut usize| {
        for p in square {
            it.run_line(&m, &format!("G1 {p} F9000"), *n).unwrap();
            *n += 1;
        }
    };
    group(&mut it, &mut n);
    it.run_line(&m, "SET_VELOCITY_LIMIT ACCEL=400 VELOCITY=40", n)
        .unwrap();
    n += 1;
    group(&mut it, &mut n);
    it.run_line(
        &m,
        &format!(
            "SET_VELOCITY_LIMIT ACCEL={} VELOCITY={} SQUARE_CORNER_VELOCITY={}",
            c.accel, c.velocity, c.square_corner_velocity
        ),
        n,
    )
    .unwrap();
    n += 1;
    assert_eq!(m.toolhead_limits(), c);
    group(&mut it, &mut n);
    it.run_line(&m, "M400", n).unwrap();
    let moves: Vec<CapturedMove> = m.take_captured_moves();
    assert_eq!(moves.len(), 12, "{moves:#?}");
    let (g1, rest) = moves.split_at(4);
    let (g2, g3) = rest.split_at(4);
    for (i, mv) in moves.iter().enumerate() {
        // The committed profile runs the queued values.
        assert!(
            (mv.run_accel - mv.accel).abs() < 1e-9
                && mv.run_peak <= mv.v_max + 1e-9
                && mv.run_entry <= mv.v_junction + 1e-9,
            "move {i}: {mv:?}"
        );
    }
    for (a, b) in g1.iter().zip(g3) {
        // Same geometry at the config's limits: the same plan limits.
        assert_eq!((a.v_max, a.accel), (b.v_max, b.accel), "{a:?} {b:?}");
        assert!(a.accel > 400.0 && a.v_max > 40.0, "{a:?}");
    }
    for mv in g2 {
        assert!(
            mv.accel <= 400.0 + 1e-9 && mv.v_max <= 40.0 + 1e-9,
            "{mv:?}"
        );
    }
    // Corners at the junctions between the groups were passed moving: the
    // groups were planned together (no stop forced by the command).
    assert!(g2[0].run_entry > 0.0 && g3[0].run_entry > 0.0, "{moves:#?}");
    let _ = m.shutdown();
    sim.stop();
}

/// G0/G1 from G-code (as a print or the daemon's console sends them) obey
/// the override with and without a bed mesh in force (user decision
/// 2026-12-03).
#[test]
fn gcode_moves_obey_the_override_with_and_without_a_mesh() {
    let cfg = config();
    let (m, sim) = up(&cfg);
    let mut it = Interpreter::default();
    it.run_line(&m, "G28", 1).unwrap();
    it.run_line(&m, "M400", 2).unwrap();
    let check = |what: &str, moves: &[CapturedMove]| {
        assert!(!moves.is_empty(), "{what}: nothing committed");
        for mv in moves {
            assert!(
                mv.accel <= 300.0 + 1e-9 && mv.run_accel <= 300.0 + 1e-9 && mv.v_max <= 40.0 + 1e-9,
                "{what}: {mv:?}"
            );
        }
    };
    m.take_captured_moves();
    it.run_line(&m, "SET_VELOCITY_LIMIT ACCEL=300 VELOCITY=40", 3)
        .unwrap();
    it.run_line(&m, "G1 X150 Y140 F12000", 4).unwrap();
    it.run_line(&m, "M400", 5).unwrap();
    assert!(m.bed_mesh().is_none());
    check("no mesh", &m.take_captured_moves());
    // The mesh is probed under the override (the probing moves keep the
    // config's limits; see `internal_moves_keep_the_config_limits`).
    it.run_line(&m, "G29", 6).unwrap();
    assert!(m.bed_mesh().is_some());
    assert_eq!(m.toolhead_limits().accel, 300.0);
    m.take_captured_moves();
    it.run_line(&m, "G1 X40 Y50 Z2 F12000", 7).unwrap();
    it.run_line(&m, "M400", 8).unwrap();
    let moves = m.take_captured_moves();
    assert!(moves.len() > 1, "mesh pieces: {moves:#?}");
    check("mesh", &moves);
    let _ = m.shutdown();
    sim.stop();
}

/// Moves the machine makes itself keep the config's toolhead limits under
/// a lowered override (user decision 2026-12-03): homing, mesh probing,
/// and `Machine::move_to` with and without a mesh, each timed against
/// what the override would force.
#[test]
fn internal_moves_keep_the_config_limits() {
    let cfg = config();
    let c = ToolheadLimits::of_config(&cfg);
    let (m, sim) = up(&cfg);
    let mut it = Interpreter::default();
    let secs = |m: &Machine, f: &mut dyn FnMut()| {
        let t = m.clock().now();
        f();
        m.clock().elapsed(t).as_secs_f64()
    };
    it.run_line(&m, "G28", 1).unwrap();
    // Homing from the same place at the config and under VELOCITY=2:
    // the same time, and far shorter than 100 mm at 2 mm/s.
    let home_from = |it: &mut Interpreter, n: usize| {
        m.move_to([Some(120.0), Some(120.0), Some(10.0)], 100.0)
            .unwrap();
        secs(&m, &mut || {
            it.run_line(&m, "G28", n).unwrap();
        })
    };
    let at_config = home_from(&mut it, 2);
    it.run_line(&m, "SET_VELOCITY_LIMIT VELOCITY=2 ACCEL=20", 3)
        .unwrap();
    let under = home_from(&mut it, 4);
    assert!(
        (under - at_config).abs() <= 0.05 * at_config && under < 100.0 / 2.0,
        "homing {at_config} s at the config, {under} s under the override"
    );
    // `move_to` without a mesh: 100 mm in far less than 100 mm / 2 mm/s.
    let r = m.move_to([Some(120.0), None, None], 100.0).unwrap();
    assert!(r.duration < 10.0, "{r:?}");
    // Mesh probing under the override: about as long as at the config.
    let probe = secs(&m, &mut || {
        it.run_line(&m, "G29", 5).unwrap();
    });
    m.set_toolhead_limits(c).unwrap();
    it.run_line(&m, "BED_MESH_CLEAR", 6).unwrap();
    let probe_cfg = secs(&m, &mut || {
        it.run_line(&m, "G29", 7).unwrap();
    });
    assert!(
        (probe - probe_cfg).abs() <= 0.05 * probe_cfg,
        "mesh probing {probe_cfg} s at the config, {probe} s under the override"
    );
    // `move_to` with a mesh in force goes through the queue: every piece
    // planned with the config's limits.
    it.run_line(&m, "SET_VELOCITY_LIMIT VELOCITY=2 ACCEL=20", 8)
        .unwrap();
    assert!(m.bed_mesh().is_some());
    m.take_captured_moves();
    let r = m.move_to([Some(40.0), Some(50.0), None], 100.0).unwrap();
    let moves = m.take_captured_moves();
    assert!(!moves.is_empty() && r.duration < 10.0, "{r:?} {moves:#?}");
    for mv in &moves {
        assert!(mv.accel > 20.0 && mv.v_max > 2.0, "{mv:?}");
    }
    assert_eq!(m.toolhead_limits().velocity, 2.0, "the override stays");
    let _ = m.shutdown();
    sim.stop();
}

/// A job starts and ends with the config's limits, whatever was set
/// before it or inside it; the file runs to Done.
#[test]
fn job_resets_limits_at_start_and_end() {
    let cfg = config();
    let ceiling = ToolheadLimits::of_config(&cfg);
    let (m, sim) = up(&cfg);
    m.set_toolhead_limits(ToolheadLimits {
        velocity: 10.0,
        accel: 100.0,
        square_corner_velocity: 1.0,
    })
    .unwrap();
    let text = "SET_VELOCITY_LIMIT\nG28\nSET_VELOCITY_LIMIT ACCEL=700 ACCEL_TO_DECEL=350\n\
                G1 X50 Y50 F9000\nSET_VELOCITY_LIMIT ACCEL=2500\nG1 X80 Y60\n\
                SET_VELOCITY_LIMIT ACCEL=700 ACCEL_TO_DECEL=350\nG1 X40 Y30\n";
    let r = Job::from_text("v.gcode", text.into(), JobOptions::default()).run(&m, |_| {});
    assert_eq!(r.status.state, JobState::Done, "{:?}", r.output);
    let out = r.output.join("\n");
    assert!(
        out.contains(&format!("accel {} mm/s^2", ceiling.accel)),
        "report at the start shows the config: {out}"
    );
    assert_eq!(out.matches("ACCEL_TO_DECEL ignored").count(), 1, "{out}");
    assert_eq!(out.matches("ACCEL capped").count(), 1, "{out}");
    assert_eq!(m.toolhead_limits(), ceiling);
    let _ = m.shutdown();
    sim.stop();
}
