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
    kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"),
            &LoadOptions {
                board_dirs: Vec::new(),
                ..Default::default()
            },
        )
        .unwrap(),
    )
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

/// The repository's slicer-style test print (8 layers: perimeters of short
/// chords, long infill lines, about 7 min of machine time).
fn test_print_job() -> Job {
    Job::open(
        root().join("configs/printers/test-print.gcode"),
        JobOptions {
            status_interval: Duration::from_millis(50),
            ..JobOptions::default()
        },
    )
    .unwrap()
}

/// Pause latency: the queue holds about `MAX_PLANNED_AHEAD` of motion
/// ahead (plus the commit horizon, `PENDING_AHEAD` and the move under
/// way), so a pause asked anywhere in the test print is at rest within
/// that bound. Pauses at 60 points, resumes at once; the print ends Done.
#[test]
fn pause_completes_within_the_queue_bound_on_the_test_print() {
    let cfg = config();
    let (m, sim) = up(&cfg, 13);
    let j = test_print_job();
    let total = j.handle().status().total_lines.unwrap();
    let h = j.handle();
    let mut next = 1;
    let mut asked_at: Option<Duration> = None;
    let mut worst = Duration::ZERO;
    let mut pauses = 0;
    let r = j.run(&m, |s: &JobStatus| match s.state {
        JobState::Running if asked_at.is_none() && s.read.lines > next * total / 61 => {
            next += 1;
            asked_at = Some(s.elapsed);
            h.pause();
        }
        JobState::Paused => {
            if let Some(t) = asked_at.take() {
                worst = worst.max(s.elapsed - t);
                pauses += 1;
                h.resume();
            }
        }
        _ => {}
    });
    let bound = kiseki_machine::MAX_PLANNED_AHEAD
        + m.queue_options().horizon
        + kiseki_machine::PENDING_AHEAD
        + Duration::from_secs(1);
    println!(
        "{} pauses, worst pause latency {worst:?} (bound {bound:?}), print {:?} (paused {:?})",
        pauses, r.status.elapsed, r.status.paused
    );
    assert_eq!(r.status.state, JobState::Done, "{:?}", r.output);
    assert!(pauses >= 55, "{pauses}");
    assert!(worst <= bound, "worst pause latency {worst:?} > {bound:?}");
    down(m, sim);
}

/// A cancel while a pause runs out acts at once (no wait for the drain).
#[test]
fn cancel_while_pausing_takes_effect_at_once() {
    let cfg = config();
    let (m, sim) = up(&cfg, 14);
    let text = program();
    let half = text.lines().count() / 2;
    let j = job(&text);
    let h = j.handle();
    let mut pausing_at: Option<Duration> = None;
    let r = j.run(&m, |s: &JobStatus| {
        if pausing_at.is_none() && s.state == JobState::Running && s.read.lines > half {
            h.pause();
        }
        if s.state == JobState::Pausing && pausing_at.is_none() {
            assert!(!s.queue.idle, "nothing to drain: the test proves nothing");
            pausing_at = Some(s.elapsed);
            h.cancel();
        }
        assert_ne!(s.state, JobState::Paused, "the cancel waited for the drain");
    });
    let t = pausing_at.unwrap();
    println!("cancelled {:?} after the pause began", r.status.elapsed - t);
    assert_eq!(r.status.state, JobState::Cancelled, "{:?}", r.output);
    assert!(r.status.elapsed - t < Duration::from_millis(600));
    assert_eq!(m.state(), State::Ready);
    all_off(&m);
    motors(&m, &sim);
    down(m, sim);
}

/// A resume while a pause runs out drops the pending pause: the job never
/// reaches Paused and ends Done without a second resume, where the
/// unpaused run ends.
#[test]
fn resume_while_pausing_drops_the_pause() {
    let (plain, want) = run_plain(7);
    let cfg = config();
    let (m, sim) = up(&cfg, 7);
    let text = program();
    let half = text.lines().count() / 2;
    let j = job(&text);
    let h = j.handle();
    let (mut asked, mut pausing) = (false, false);
    let r = j.run(&m, |s: &JobStatus| {
        if !asked && s.state == JobState::Running && s.read.lines > half {
            asked = true;
            h.pause();
        }
        if s.state == JobState::Pausing && !pausing {
            pausing = true;
            h.resume();
        }
        assert_ne!(s.state, JobState::Paused);
    });
    assert!(pausing);
    assert_eq!(r.status.state, JobState::Done, "{:?}", r.output);
    assert_eq!(motors(&m, &sim), want);
    assert_eq!(r.interpreter.e, plain.interpreter.e);
    down(m, sim);
}

/// A panic in the status callback (user code on a daemon's thread) ends
/// the job Failed with motion stopped and every heater and fan off; the
/// machine stays Ready.
#[test]
fn a_panicking_status_callback_fails_the_job_safely() {
    let cfg = config();
    let (m, sim) = up(&cfg, 15);
    let text = program();
    let half = text.lines().count() / 2;
    let r = job(&text).run(&m, |s: &JobStatus| {
        if s.read.lines > half {
            panic!("callback bug");
        }
    });
    let JobState::Failed(why) = &r.status.state else {
        panic!("{}", r.status.state)
    };
    assert!(why.contains("callback bug"), "{why}");
    assert_eq!(m.state(), State::Ready);
    assert!(m.queue_health().idle, "{:?}", m.queue_health());
    all_off(&m);
    motors(&m, &sim);
    // At rest where the queued view says.
    let p = sim.toolhead();
    let q = m.queued_pose().unwrap();
    for i in 0..3 {
        assert!((p[i] - q[i]).abs() < 0.01, "{p:?} {q:?}");
    }
    down(m, sim);
}

/// A file with bytes that are not UTF-8 (in a comment) prints: lines are
/// decoded lossily, never refused.
#[test]
fn a_file_with_non_utf8_bytes_prints() {
    let cfg = config();
    let (m, sim) = up(&cfg, 16);
    let dir = std::env::temp_dir().join(format!("kiseki-job-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("latin1.gcode");
    let mut bytes = b"G28\n; caf\xe9 by \xff\xfe slicer\nG1 X50 Y50 F6000\n".to_vec();
    bytes.extend_from_slice(b"G1 X60 Y60 F6000");
    std::fs::write(&path, &bytes).unwrap();
    let j = Job::open(&path, JobOptions::default()).unwrap();
    assert_eq!(j.handle().status().total_lines, Some(4));
    let r = j.run(&m, |_| {});
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(r.status.state, JobState::Done, "{:?}", r.output);
    assert_eq!(r.status.done.lines, 4);
    let p = sim.toolhead();
    assert!(
        (p[0] - 60.0).abs() < 0.01 && (p[1] - 60.0).abs() < 0.01,
        "{p:?}"
    );
    down(m, sim);
}

/// ksk-ah7s: the Ender 3 config with the shortest host-loss timeout (1 s).
fn config_1s() -> PrinterConfig {
    let text =
        std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
            .unwrap()
            .replacen(
                "    link \"usb\" id=\"replace-with-your-id\"\n",
                "    link \"usb\" id=\"replace-with-your-id\"\n    host-loss-timeout 1\n",
                1,
            );
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("job-liveness");
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("printer.kdl");
    std::fs::write(&f, text).unwrap();
    let cfg = kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            &f,
            &LoadOptions {
                board_dirs: vec![root().join("configs/boards")],
                ..Default::default()
            },
        )
        .unwrap(),
    );
    assert_eq!(
        cfg.devices[0].host_loss_timeout,
        kiseki_config::HostLossTimeout::Millis(1_000)
    );
    cfg
}

/// ksk-ah7s: with a 1 s host-loss timeout, a `G4` dwell of 12 s and a
/// pause held 12 s (drivers enabled, heaters at target) never release a
/// driver: the session's lifeline (`kiseki/host/alive`) keeps going while
/// the job waits; the print ends Done with no fault.
#[test]
fn long_dwell_and_long_pause_hold_at_the_shortest_timeout() {
    let cfg = config_1s();
    let (m, sim) = up(&cfg, 7);
    let mut text = program();
    let half = text.lines().count() / 2;
    // A 12 s dwell a quarter of the way in.
    let quarter = text.lines().count() / 4;
    text = text
        .lines()
        .enumerate()
        .map(|(i, l)| {
            if i == quarter {
                format!("G4 P12000\n{l}\n")
            } else {
                format!("{l}\n")
            }
        })
        .collect();
    let on = sim.device(0).outputs().enabled;
    assert!(on.iter().any(|e| *e));
    let j = job(&text);
    let h = j.handle();
    let mut asked = false;
    let r = j.run(&m, |s: &JobStatus| {
        assert_eq!(sim.device(0).outputs().enabled, on, "a driver released");
        if !asked && s.state == JobState::Running && s.read.lines > half {
            asked = true;
            h.pause();
        }
        if s.state == JobState::Paused && s.paused >= Duration::from_secs(12) {
            h.resume();
        }
    });
    assert_eq!(r.status.state, JobState::Done, "{:?}", r.output);
    assert!(r.status.paused >= Duration::from_secs(12));
    assert_eq!(sim.device(0).outputs().enabled, on);
    m.with_devices(|devs, _| {
        assert_eq!(devs[0].client.clear_fault().unwrap(), None);
    });
    down(m, sim);
}

/// Review finding 1 (ksk-ah7s): the same 12 s dwell and 12 s pause on a
/// BARE config: no heaters, temperature sensors, fans, LEDs or neopixels
/// and no M104/M140/M106 in the program, so no periodic `heater/set` or
/// `fan/set` (which COUNT as host traffic at the device) can hide a broken
/// lifeline; only `kiseki/host/alive` (the idle service, and the print
/// run's `sample_async` while moves are queued) restarts the 1 s timer.
/// Asserted on the device: the longest time without a counting message
/// over the whole run is at most 250 ms + the 20 ms service pass + link.
#[test]
fn bare_long_dwell_and_long_pause_hold_at_the_shortest_timeout() {
    let mut cfg = config_1s();
    cfg.heaters.clear();
    cfg.sensors.clear();
    cfg.fans.clear();
    cfg.leds.clear();
    cfg.neopixels.clear();
    // Extrusion needs a heater (cold-extrusion guard): XYZ moves only.
    cfg.extruder = None;
    let (sim, links) = SimPrinter::spawn(
        &cfg,
        &SimOptions {
            clock: Some(kiseki_time::World::new(9)),
            start: Some([100.0, 100.0, 10.0]),
            record_host_heard: true,
            ..SimOptions::default()
        },
    )
    .unwrap();
    let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    let from = sim.device(0).host_heard_len();
    let program: String = generate(&TestPrint {
        layers: 3,
        centre: [110.0, 110.0],
        radius: 8.0,
        chord: 0.4,
        heat: None,
    })
    .lines()
    .filter(|l| *l != "M84" && !l.starts_with("M82") && !l.starts_with("M83"))
    .map(|l| {
        let w: Vec<&str> = l
            .split_whitespace()
            .filter(|t| !t.starts_with('E') || l.starts_with(';'))
            .collect();
        // A command left with no word (`G92 E0`, `G1 E-1 F...`) would act
        // on every axis (`G92`) or only set the feed: drop it.
        let had_e = l.split_whitespace().any(|t| t.starts_with('E'));
        if had_e && (w.len() < 2 || w.iter().skip(1).all(|t| t.starts_with('F'))) {
            String::new()
        } else {
            format!("{}\n", w.join(" "))
        }
    })
    .collect();
    assert!(!program.contains("M104") && !program.contains("M140") && !program.contains("M106"));
    let half = program.lines().count() / 2;
    let quarter = program.lines().count() / 4;
    let text: String = program
        .lines()
        .enumerate()
        .map(|(i, l)| {
            if i == quarter {
                format!("G4 P12000\n{l}\n")
            } else {
                format!("{l}\n")
            }
        })
        .collect();
    let on = sim.device(0).outputs().enabled;
    assert!(on.iter().any(|e| *e));
    let j = job(&text);
    let h = j.handle();
    let mut asked = false;
    let r = j.run(&m, |s: &JobStatus| {
        assert_eq!(sim.device(0).outputs().enabled, on, "a driver released");
        if !asked && s.state == JobState::Running && s.read.lines > half {
            asked = true;
            h.pause();
        }
        if s.state == JobState::Paused && s.paused >= Duration::from_secs(12) {
            h.resume();
        }
    });
    assert_eq!(r.status.state, JobState::Done, "{:?}", r.output);
    assert!(r.status.paused >= Duration::from_secs(12));
    assert_eq!(sim.device(0).outputs().enabled, on);
    let (gap, n) = sim.device(0).host_heard_max_gap(from).unwrap();
    println!("bare print: {n} restarts, longest gap {gap:?}");
    // 250 ms lifeline period + one 20 ms service pass + the 200 us links.
    assert!(gap <= Duration::from_millis(271), "{gap:?}");
    m.with_devices(|devs, _| {
        assert_eq!(devs[0].client.clear_fault().unwrap(), None);
    });
    down(m, sim);
}
