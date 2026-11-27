// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Print jobs on the simulated Ender 3 config, in virtual time: a full
//! heated print, pause and resume (same end result as unpaused), cancel,
//! a machine fault mid-job, pause while waiting in M109.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_gcode::job::{Job, JobOptions, JobReport, JobState, JobStatus};
use kiseki_gcode::testprint::{Heat, TestPrint, generate};
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::{Machine, MachineOptions, State};
use kiseki_sim::ChannelFault;
use std::path::{Path, PathBuf};
use std::time::Duration;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn config() -> PrinterConfig {
    PrinterConfig::load(
        root().join("printers/ender3-skr-mini.kdl"),
        &LoadOptions {
            board_dirs: vec![root().join("boards")],
        },
    )
    .unwrap()
}

fn up(cfg: &PrinterConfig, seed: u64) -> (Machine, SimPrinter) {
    let (sim, links) = SimPrinter::spawn(
        cfg,
        &SimOptions {
            clock: Some(kiseki_time::World::new(seed)),
            start: Some([100.0, 100.0, 10.0]),
            ..SimOptions::default()
        },
    )
    .unwrap();
    let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    (m, sim)
}

fn down(m: Machine, sim: SimPrinter) {
    let _ = m.shutdown();
    drop(m);
    sim.stop();
}

/// Three heated layers, without the final M84 (motor positions checked).
fn program() -> String {
    generate(&TestPrint {
        layers: 3,
        centre: [110.0, 110.0],
        radius: 8.0,
        chord: 0.4,
        heat: Some(Heat {
            bed: 60.0,
            hotend: 205.0,
        }),
    })
    .lines()
    .filter(|l| *l != "M84")
    .map(|l| format!("{l}\n"))
    .collect()
}

fn job(text: &str) -> Job {
    Job::from_text(
        "test.gcode",
        text.to_string(),
        JobOptions {
            status_interval: Duration::from_millis(100),
            ..JobOptions::default()
        },
    )
}

/// Simulated motors = host mirror.
fn motors(m: &Machine, sim: &SimPrinter) -> Vec<i64> {
    let host: Vec<i64> = m.position().motors.iter().map(|x| x.usteps).collect();
    assert_eq!(sim.motor_steps(), host, "device and host disagree");
    host
}

fn all_off(m: &Machine) {
    assert!(
        m.temperatures().iter().all(|h| h.target == 0.0),
        "{:?}",
        m.temperatures()
    );
    assert!(m.fans().iter().all(|f| f.duty == 0.0), "{:?}", m.fans());
}

fn run_plain(seed: u64) -> (JobReport, Vec<i64>) {
    let cfg = config();
    let (m, sim) = up(&cfg, seed);
    let mut seen = Vec::new();
    let r = job(&program()).run(&m, |s| seen.push(s.clone()));
    let pos = motors(&m, &sim);
    assert_eq!(m.state(), State::Ready);
    all_off(&m);
    // Progress was reported while it ran, executed behind read.
    assert!(seen.len() > 20, "{} status refreshes", seen.len());
    assert!(seen.iter().any(|s| s.done.lines < s.read.lines));
    assert!(seen.iter().any(|s| s.remaining.is_some()));
    assert!(seen.iter().any(|s| s.waiting.as_deref() == Some("hotend")));
    assert!(
        seen.iter()
            .all(|s| s.done.lines <= s.read.lines && s.done.bytes <= s.read.bytes)
    );
    down(m, sim);
    (r, pos)
}

#[test]
fn full_heated_print_runs_to_done() {
    let (r, _) = run_plain(7);
    let s = &r.status;
    println!("{}", s.line());
    assert_eq!(s.state, JobState::Done, "{:?}", r.output);
    assert_eq!(r.exit_code(), 0);
    assert_eq!(Some(s.done.lines), s.total_lines);
    assert_eq!(Some(s.done.bytes), s.total_bytes);
    assert_eq!(s.fraction(), Some(1.0));
    assert_eq!(s.done.layer, Some(3));
    assert!(s.elapsed > Duration::from_secs(30), "{:?}", s.elapsed);
    assert_eq!(s.paused, Duration::ZERO);
}

/// Pause mid-print, hold for 5 s (heaters at target, toolhead at rest),
/// resume: the motors and the G-code E end exactly where the unpaused run
/// ends.
#[test]
fn pause_and_resume_ends_where_the_unpaused_run_ends() {
    let (plain, want) = run_plain(7);
    let cfg = config();
    let (m, sim) = up(&cfg, 7);
    let text = program();
    let half = text.lines().count() / 2;
    let j = job(&text);
    let h = j.handle();
    let (mut paused_seen, mut asked) = (0, false);
    let r = j.run(&m, |s: &JobStatus| {
        if !asked && s.state == JobState::Running && s.read.lines > half {
            asked = true;
            h.pause();
        }
        if s.state == JobState::Paused {
            paused_seen += 1;
            // At rest, executed = read, heaters still on.
            assert!(s.queue.idle, "{:?}", s.queue);
            assert_eq!(s.done, s.read);
            assert!(s.heaters.iter().all(|h| h.target > 0.0), "{:?}", s.heaters);
            let p = m.position().toolhead;
            let q = m.queued_pose().unwrap();
            for i in 0..3 {
                assert!((p[i].unwrap() - q[i]).abs() < 0.01, "{p:?} {q:?}");
            }
            if s.paused >= Duration::from_secs(5) {
                h.resume();
            }
        }
    });
    assert_eq!(r.status.state, JobState::Done, "{:?}", r.output);
    assert!(paused_seen > 10);
    assert!(r.status.paused >= Duration::from_secs(5));
    assert_eq!(motors(&m, &sim), want);
    assert_eq!(r.interpreter.e, plain.interpreter.e);
    assert_eq!(r.interpreter.moves, plain.interpreter.moves);
    all_off(&m);
    down(m, sim);
}

/// Cancel mid-print: motion stops cleanly well before the end, heaters
/// and fans off (on the device too), motors enabled and homed, machine
/// Ready (not Faulted), host and device agree.
#[test]
fn cancel_mid_print_stops_cleanly_with_heaters_off() {
    let cfg = config();
    let (m, sim) = up(&cfg, 8);
    let text = program();
    let total = text.lines().count();
    let half = total / 2;
    let j = job(&text);
    let h = j.handle();
    let r = j.run(&m, |s: &JobStatus| {
        if s.read.lines > half {
            h.cancel();
        }
    });
    let s = &r.status;
    assert_eq!(s.state, JobState::Cancelled, "{:?}", r.output);
    assert_eq!(r.exit_code(), 2);
    assert!(s.read.lines < total * 3 / 4, "{} of {total}", s.read.lines);
    assert_eq!(m.state(), State::Ready);
    assert_eq!(m.homed(), [true; 3]);
    assert_eq!(m.motion_stats().last_fault, None);
    all_off(&m);
    motors(&m, &sim);
    // At rest where the queued view says.
    let p = sim.toolhead();
    let q = m.queued_pose().unwrap();
    for i in 0..3 {
        assert!((p[i] - q[i]).abs() < 0.01, "{p:?} {q:?}");
    }
    m.clock().sleep(Duration::from_millis(300));
    for hc in &cfg.heaters {
        let on = sim
            .device(hc.output.device)
            .thermal()
            .lock()
            .unwrap()
            .heater_on[usize::from(hc.output.index)];
        assert!(!on, "{} output still on", hc.name);
    }
    // The machine takes new work after a cancel.
    let again = job("G1 X50 Y50 F6000\n").run(&m, |_| {});
    assert_eq!(again.status.state, JobState::Done);
    down(m, sim);
}

/// A device-latched thermal fault mid-job: the job fails, the machine is
/// Faulted with every heater off, exit code 1.
#[test]
fn machine_fault_mid_print_fails_the_job() {
    let cfg = config();
    let (m, sim) = up(&cfg, 9);
    let text = program();
    let third = text.lines().count() / 3;
    let hc = cfg.heaters.iter().find(|h| h.name == "hotend").unwrap();
    let th = sim.device(hc.output.device).thermal();
    let j = job(&text);
    let mut shorted = false;
    let r = j.run(&m, |s: &JobStatus| {
        if !shorted && s.read.lines > third {
            shorted = true;
            th.lock().unwrap().channel_fault[usize::from(hc.sensor.index)] =
                Some(ChannelFault::Short);
        }
    });
    println!("{}", r.status.state);
    assert!(matches!(r.status.state, JobState::Failed(_)));
    assert_eq!(r.exit_code(), 1);
    assert!(matches!(m.state(), State::Faulted(_)), "{}", m.state());
    assert!(m.temperatures().iter().all(|h| h.target == 0.0));
    m.clock().sleep(Duration::from_millis(300));
    assert!(!th.lock().unwrap().heater_on[usize::from(hc.output.index)]);
    down(m, sim);
}

/// Pause while M109 waits: paused at once, the hotend keeps its target;
/// resume restarts the wait and the job completes.
#[test]
fn pause_while_waiting_in_m109() {
    let cfg = config();
    let (m, sim) = up(&cfg, 10);
    let j = job(&program());
    let h = j.handle();
    let (mut asked, mut paused) = (false, false);
    let r = j.run(&m, |s: &JobStatus| {
        if !asked && s.state == JobState::Running && s.waiting.as_deref() == Some("hotend") {
            asked = true;
            h.pause();
        }
        if s.state == JobState::Paused {
            paused = true;
            let hot = s.heaters.iter().find(|h| h.name == "hotend").unwrap();
            assert_eq!(hot.target, 205.0);
            if s.paused >= Duration::from_secs(3) {
                h.resume();
            }
        }
    });
    assert!(paused);
    assert_eq!(r.status.state, JobState::Done, "{:?}", r.output);
    down(m, sim);
}

/// Cancel during a heat wait: every heater off, machine Ready (the same
/// end state as an abort of the wait, user decision 2026-11-27).
#[test]
fn cancel_while_waiting_in_m109() {
    let cfg = config();
    let (m, sim) = up(&cfg, 11);
    let j = job(&program());
    let h = j.handle();
    let r = j.run(&m, |s: &JobStatus| {
        if s.waiting.is_some() {
            h.cancel();
        }
    });
    assert_eq!(r.status.state, JobState::Cancelled);
    assert_eq!(m.state(), State::Ready);
    all_off(&m);
    down(m, sim);
}

/// The hotend turned off mid-print (below `min-extrude-temp` while
/// extruding): a machine fault at commit time (user decision 2026-11-27),
/// the job ends Failed.
#[test]
fn cold_extrusion_mid_print_fails_the_job() {
    let cfg = config();
    let (m, sim) = up(&cfg, 12);
    let text = program();
    let half = text.lines().count() / 2;
    let j = job(&text);
    let mut off = false;
    let r = j.run(&m, |s: &JobStatus| {
        if !off && s.read.lines > half {
            off = true;
            m.set_temperature("hotend", 0.0).unwrap();
        }
    });
    let JobState::Failed(why) = &r.status.state else {
        panic!("{}", r.status.state)
    };
    assert!(why.contains("cold extrusion"), "{why}");
    assert!(matches!(m.state(), State::Faulted(_)));
    assert!(m.temperatures().iter().all(|h| h.target == 0.0));
    down(m, sim);
}
