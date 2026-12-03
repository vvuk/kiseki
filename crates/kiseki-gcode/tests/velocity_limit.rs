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
use kiseki_machine::{Machine, MachineOptions, ToolheadLimits};
use std::path::{Path, PathBuf};

fn config() -> PrinterConfig {
    kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../..")
                .join("configs/printers/ender3-skr-mini.kdl"),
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
    let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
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

/// Moves queued before the command keep their planned limits while it
/// changes the limits of later moves: the queue is not drained.
#[test]
fn queued_moves_keep_their_limits() {
    let cfg = config();
    let (m, sim) = up(&cfg);
    let mut it = Interpreter::default();
    it.run_line(&m, "G28", 1).unwrap();
    it.run_line(&m, "G1 X20 Y20 F6000", 2).unwrap();
    let before = m.last_queued_limits().unwrap();
    it.run_line(&m, "G1 X120 Y20 F6000", 3).unwrap();
    let first = m.last_queued_limits().unwrap();
    it.run_line(&m, "SET_VELOCITY_LIMIT ACCEL=400 VELOCITY=40", 4)
        .unwrap();
    it.run_line(&m, "G1 X120 Y120 F6000", 5).unwrap();
    let after = m.last_queued_limits().unwrap();
    assert!(before.1 > 400.0 && first.1 > 400.0, "{before:?} {first:?}");
    assert!(
        after.1 <= 400.0 + 1e-9 && after.0 <= 40.0 + 1e-9,
        "{after:?}"
    );
    it.run_line(&m, "M400", 6).unwrap();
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
