// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The speed and flow factors as a shared cell (`MotionFactors`, K-685,
//! `docs/proposals/explicit-actions-proposal.md` section 5) on the simulated Ender 3,
//! in virtual time: a change from another thread applies from the next
//! planned move and the next chord of a running arc; a later `M220`
//! overrides it; a job resets both to 100 % at its start and at its end.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_gcode::job::{Job, JobOptions, JobState, JobStatus};
use kiseki_gcode::{Factors, Interpreter, MotionFactors};
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::{Machine, MachineOptions};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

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
    // Motion only: the hotend stays cold.
    m.set_extrusion_guard(Arc::new(kiseki_machine::AllowExtrusion));
    m.enable().unwrap();
    (sim, m)
}

fn down(m: Machine, sim: SimPrinter) {
    let _ = m.shutdown();
    drop(m);
    sim.stop();
}

fn cruise(m: &Machine) -> f64 {
    m.last_queued_move().1.expect("a queued move")
}

/// A console arc of about a minute at 10 mm/s (`G2 ... I100`, full
/// circle): a speed change written by another thread 20 s in reaches the
/// chords planned after it (5 mm/s), not those already queued; the next
/// G1 takes it too, and an `M220` read later overrides it.
#[test]
fn a_change_applies_from_the_next_move_and_chord() {
    let (sim, m) = bring_up(41);
    let m = Arc::new(m);
    let mut it = Interpreter::default();
    let cell = it.factors.clone();
    it.run(
        &m,
        "G28\nG1 Z5 F3000\nG1 X17.5 Y117.5 F6000\nM400\n".as_bytes(),
        |_| {},
    )
    .unwrap();
    let clk = m.clock().clone();
    // (moves queued, cruise) just before and some time after the change.
    let seen = Arc::new(Mutex::new(Vec::new()));
    let writer = {
        let (clk2, m2, cell, seen) = (clk.clone(), m.clone(), cell.clone(), seen.clone());
        clk.spawn("factors-writer", move || {
            clk2.sleep(Duration::from_secs(20));
            seen.lock().unwrap().push(m2.last_queued_move());
            cell.apply(Some(50.0), None).unwrap();
            clk2.sleep(Duration::from_secs(10));
            seen.lock().unwrap().push(m2.last_queued_move());
        })
        .unwrap()
    };
    it.run(&m, "G2 X17.5 Y117.5 I100 J0 F600\n".as_bytes(), |_| {})
        .unwrap();
    writer.join().unwrap();
    let seen = seen.lock().unwrap().clone();
    let (before_n, before) = seen[0];
    let (after_n, after) = seen[1];
    // The chords queued before the change keep 10 mm/s; those planned
    // after it run at half.
    assert!((before.unwrap() - 10.0).abs() < 1e-9, "{seen:?}");
    assert!(after_n > before_n, "{seen:?}");
    assert!((after.unwrap() - 5.0).abs() < 1e-9, "{seen:?}");
    // The last chord, and the next G1, at half.
    assert!((cruise(&m) - 5.0).abs() < 1e-9);
    it.run(&m, "G1 X30 F600\n".as_bytes(), |_| {}).unwrap();
    assert!((cruise(&m) - 5.0).abs() < 1e-9);
    // A later M220 overrides the written value.
    it.run(&m, "M220 S100\nG1 X40 F600\nM400\n".as_bytes(), |_| {})
        .unwrap();
    assert_eq!(cell.get(), Factors::default());
    assert!((cruise(&m) - 10.0).abs() < 1e-9);
    let m = Arc::try_unwrap(m).ok().unwrap();
    down(m, sim);
}

/// The flow factor scales the filament of an extruding X/Y move from the
/// next move on, and only there (not an E-only move).
#[test]
fn flow_applies_to_the_next_extruding_move() {
    let (sim, m) = bring_up(42);
    let mut it = Interpreter::default();
    it.run(
        &m,
        "G28\nG1 Z5 F3000\nG1 X50 Y50 F6000\nM83\n".as_bytes(),
        |_| {},
    )
    .unwrap();
    let e = |m: &Machine| m.queued_pose().unwrap()[3];
    let e0 = e(&m);
    it.factors.apply(None, Some(50.0)).unwrap();
    it.run(&m, "G1 X60 E2 F1200\n".as_bytes(), |_| {}).unwrap();
    assert!((e(&m) - e0 - 1.0).abs() < 1e-9, "{}", e(&m) - e0);
    // E-only: the G-code amount.
    it.run(&m, "G1 E2 F1200\nM400\n".as_bytes(), |_| {})
        .unwrap();
    assert!((e(&m) - e0 - 3.0).abs() < 1e-9, "{}", e(&m) - e0);
    down(m, sim);
}

fn job(text: &str, factors: &MotionFactors) -> Job {
    Job::from_text(
        "factors.gcode",
        text.to_string(),
        JobOptions {
            status_interval: Duration::from_millis(100),
            factors: factors.clone(),
            ..JobOptions::default()
        },
    )
}

/// Decision 6: a job starts at 100 % whatever the console set, a file's
/// `M220`/`M221` last until its end, and every end (done, failed,
/// cancelled) puts both back to 100 %.
#[test]
fn a_job_resets_the_factors_at_start_and_end() {
    let (sim, m) = bring_up(43);
    let mut it = Interpreter::default();
    let cell = it.factors.clone();
    it.run(&m, "G28\nG1 Z5 F3000\n".as_bytes(), |_| {}).unwrap();
    // The cancelled one is long enough that its lines are still being
    // read when the cancel comes.
    let long = format!(
        "G1 X50 Y50 F6000\nM220 S50\n{}",
        "G1 X150 F600\nG1 X50 F600\n".repeat(10)
    );
    let ends = [
        (
            "G1 X50 Y50 F6000\nM220 S50\nM221 S90\nG1 X60 F600\n",
            "done",
        ),
        (
            "G1 X50 Y50 F6000\nM220 S50\nG1 X60 F600\nG1 X9999\n",
            "failed",
        ),
        (long.as_str(), "cancelled"),
    ];
    for (text, end) in ends {
        cell.apply(Some(80.0), Some(120.0)).unwrap();
        let j = job(text, &cell);
        // The cancelled one: cancelled 5 s in by a thread that reads the
        // cell first (the file's M220 in force).
        let canceller = (end == "cancelled").then(|| {
            let (h, clk, cell) = (j.handle(), m.clock().clone(), cell.clone());
            m.clock()
                .spawn("canceller", move || {
                    clk.sleep(Duration::from_secs(5));
                    let seen = cell.get();
                    h.cancel();
                    seen
                })
                .unwrap()
        });
        let mut first: Option<Factors> = None;
        let r = j.run(&m, |_: &JobStatus| {
            if first.is_none() {
                first = Some(cell.get());
            }
        });
        let state = r.status.state.to_string();
        assert!(state.starts_with(end), "{end}: {state} {:?}", r.output);
        assert_eq!(first, Some(Factors::default()), "{end}");
        if let Some(c) = canceller {
            assert_eq!(
                c.join().unwrap().speed,
                50.0,
                "the file's M220 lasts the job"
            );
        }
        assert_eq!(cell.get(), Factors::default(), "{end}");
        assert_ne!(r.status.state, JobState::Idle);
    }
    down(m, sim);
}
