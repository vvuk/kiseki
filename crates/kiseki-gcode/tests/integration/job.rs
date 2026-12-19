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
    assert!(
        seen.iter()
            .any(|s| s.waiting.as_deref() == Some("heating hotend"))
    );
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
        if !asked && s.state == JobState::Running && s.waiting.as_deref() == Some("heating hotend")
        {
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
/// extruding): the job ends Failed, every target 0. The moves already
/// queued meet the commit-time guard (a machine fault, user decision
/// 2026-11-27) unless the next line read is refused first (K-406: the
/// target is already 0 when it is queued; the job stops motion, no
/// fault). Here the refusal comes first.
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
    println!("{why}; {}", m.state());
    assert!(why.contains("extrusion refused"), "{why}");
    assert!(why.contains("target is 0 °C"), "{why}");
    assert_eq!(m.state(), State::Ready);
    assert!(m.temperatures().iter().all(|h| h.target == 0.0));
    down(m, sim);
}

/// K-406: a file that turns the hotend off and waits for it, then
/// extrudes on the still-hot nozzle: the job fails with the queue-time
/// refusal at that line, the machine stays Ready (no fault), nothing was
/// extruded.
#[test]
fn extrude_after_m104_s0_in_a_job_fails_the_job_without_a_fault() {
    let cfg = config();
    let (m, sim) = up(&cfg, 13);
    let text =
        "G28\nG1 Z5 F600\nM109 S200\nM83\nG1 E1 F300\nM104 S0\nM400\nG1 E5 F300\nG1 X50 F6000\n";
    let r = job(text).run(&m, |_| {});
    let JobState::Failed(why) = &r.status.state else {
        panic!("{}", r.status.state)
    };
    println!("{why}");
    assert!(why.contains("line 8"), "{why}");
    assert!(why.contains("extrusion refused"), "{why}");
    assert!(why.contains("target is 0 °C"), "{why}");
    assert_eq!(r.exit_code(), 1);
    assert_eq!(m.state(), State::Ready);
    assert_eq!(m.motion_stats().last_fault, None);
    let xs = cfg.extruder().unwrap().steppers[0];
    let e = sim.motor_steps()[xs] as f64 / cfg.steppers[xs].steps_per_mm();
    assert!((e - 1.0).abs() < 0.01, "{e}");
    down(m, sim);
}

/// The repository's slicer-style test print (8 layers: perimeters of short
/// chords, long infill lines, about 7 min of machine time).
fn test_print_job() -> Job {
    Job::open(
        root().join("data/test-data/test-print.gcode"),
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
/// `pwm/set` (which COUNT as host traffic at the device) can hide a broken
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
    cfg.toolheads[0].extruder = None;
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

// ------------------------------------------------- heater builtins in a job

/// The heater-command fixture (`configs/sim/trident-chamber-heat.kdl`: the
/// Trident example plus heater `chamber_heat` on main:HE1/main:TH0; the
/// standalone sensor `chamber` reads ambient), enabled.
fn chamber_up(seed: u64) -> (Machine, SimPrinter) {
    let cfg = PrinterConfig::load(
        root().join("configs/sim/trident-chamber-heat.kdl"),
        &LoadOptions {
            board_dirs: vec![root().join("configs/boards")],
            ..Default::default()
        },
    )
    .unwrap();
    up(&cfg, seed)
}

fn targets(m: &Machine) -> Vec<(String, f64)> {
    m.temperatures()
        .into_iter()
        .map(|h| (h.name, h.target))
        .collect()
}

/// A named set and a wait on the heater's own thermistor, then on the
/// standalone sensor: the wait takes virtual time, the status names the
/// source (not `heating`) while it waits and clears it after; no output
/// line; all-off zeroes every target at once.
#[test]
fn range_wait_in_a_job_names_its_source_and_clears_it() {
    let (m, sim) = chamber_up(31);
    let text = "SET_HEATER_TEMPERATURE HEATER=chamber_heat TARGET=45\n\
                TEMPERATURE_WAIT HEATER=chamber_heat MINIMUM=35 MAXIMUM=46\n\
                TEMPERATURE_WAIT SENSOR=chamber MINIMUM=0 MAXIMUM=40\n\
                TURN_OFF_HEATERS\n";
    let clk = m.clock().clone();
    let t0 = clk.now();
    let mut seen: Vec<String> = Vec::new();
    let mut lines: Vec<String> = Vec::new();
    let r = job(text).run(&m, |s: &JobStatus| {
        if let Some(w) = &s.waiting
            && seen.last() != Some(w)
        {
            seen.push(w.clone());
            lines.push(s.line());
        }
    });
    assert_eq!(r.status.state, JobState::Done, "{:?}", r.output);
    assert!(r.output.is_empty(), "no output on success: {:?}", r.output);
    assert_eq!(
        seen,
        [
            "waiting for heater chamber_heat",
            "waiting for sensor chamber"
        ],
        "{lines:?}"
    );
    assert!(
        lines[0].contains("(waiting for heater chamber_heat)"),
        "{lines:?}"
    );
    assert!(
        lines[1].contains("(waiting for sensor chamber)"),
        "{lines:?}"
    );
    assert!(lines.iter().all(|l| !l.contains("heating")), "{lines:?}");
    assert_eq!(r.status.waiting, None);
    assert!(
        clk.elapsed(t0) > Duration::from_secs(2),
        "the heater took time"
    );
    assert!(targets(&m).iter().all(|(_, t)| *t == 0.0));
    down(m, sim);
}

/// The 30-minute deadline is the wait's own and counts paused time: a
/// pause and resume does not renew it, and it expires while paused. The
/// job then fails (not cancelled) with the timeout, no later line is
/// read, every heater is off.
#[test]
fn range_wait_deadline_runs_through_pause_and_expires_while_paused() {
    let (m, sim) = chamber_up(32);
    m.set_temperature("chamber_heat", 30.0).unwrap();
    let text = "TEMPERATURE_WAIT SENSOR=chamber MINIMUM=200\n\
                SET_HEATER_TEMPERATURE HEATER=chamber_heat TARGET=50\n";
    let clk = m.clock().clone();
    let j = job(text);
    let h = j.handle();
    let t0 = clk.now();
    let mut step = 0;
    let mut states = Vec::new();
    let r = j.run(&m, |s: &JobStatus| {
        let t = clk.elapsed(t0);
        if states.last() != Some(&s.state) {
            states.push(s.state.clone());
        }
        match step {
            0 if t > Duration::from_secs(5) => {
                h.pause();
                step = 1;
            }
            1 if t > Duration::from_secs(600) => {
                assert_eq!(s.state, JobState::Paused);
                assert_eq!(s.waiting.as_deref(), Some("waiting for sensor chamber"));
                h.resume();
                step = 2;
            }
            2 if t > Duration::from_secs(1200) => {
                h.pause();
                step = 3;
            }
            _ => {}
        }
    });
    let took = clk.elapsed(t0);
    let JobState::Failed(why) = &r.status.state else {
        panic!("{:?}", r.status.state)
    };
    assert!(
        why.contains("sensor `chamber` did not read at least 200") && why.contains("within 1800 s"),
        "{why}"
    );
    assert!(
        took >= Duration::from_secs(1800) && took < Duration::from_secs(1802),
        "the deadline was not renewed by the resume: {took:?}"
    );
    assert_eq!(
        states,
        [
            JobState::Running,
            JobState::Pausing,
            JobState::Paused,
            JobState::Running,
            JobState::Pausing,
            JobState::Paused,
            r.status.state.clone()
        ]
    );
    assert!(
        r.status.paused > Duration::from_secs(1100),
        "{:?}",
        r.status.paused
    );
    assert_eq!(r.status.read.lines, 1, "no line after the failed wait");
    assert_eq!(r.status.waiting, None);
    assert!(targets(&m).iter().all(|(_, t)| *t == 0.0));
    assert_eq!(m.state(), State::Ready);
    down(m, sim);
}

/// Cancel during the wait: Cancelled, not Failed; the next line is never
/// read; heaters off.
#[test]
fn cancel_during_a_range_wait() {
    let (m, sim) = chamber_up(33);
    m.set_temperature("chamber_heat", 30.0).unwrap();
    let text = "TEMPERATURE_WAIT HEATER=chamber_heat MINIMUM=79\n\
                SET_HEATER_TEMPERATURE HEATER=chamber_heat TARGET=50\n";
    let clk = m.clock().clone();
    let j = job(text);
    let h = j.handle();
    let t0 = clk.now();
    let r = j.run(&m, |_| {
        if clk.elapsed(t0) > Duration::from_secs(3) {
            h.cancel();
        }
    });
    assert_eq!(r.status.state, JobState::Cancelled);
    assert!(clk.elapsed(t0) < Duration::from_secs(4));
    assert_eq!(r.status.read.lines, 1);
    assert_eq!(r.status.waiting, None);
    assert!(targets(&m).iter().all(|(_, t)| *t == 0.0));
    down(m, sim);
}

/// A machine abort while the wait drains queued motion, and while it
/// polls: the job fails with the abort, no later line, heaters off.
#[test]
fn abort_during_the_drain_and_during_the_wait() {
    for (seed, at, dwell) in [(34, 1, "G4 S5\n"), (35, 3, "")] {
        let (m, sim) = chamber_up(seed);
        m.set_temperature("chamber_heat", 30.0).unwrap();
        let text = format!(
            "{dwell}TEMPERATURE_WAIT SENSOR=chamber MINIMUM=200\n\
             SET_HEATER_TEMPERATURE HEATER=chamber_heat TARGET=50\n"
        );
        let clk = m.clock().clone();
        let t0 = clk.now();
        let mut aborted = false;
        let r = job(&text).run(&m, |s: &JobStatus| {
            if !aborted && clk.elapsed(t0) > Duration::from_secs(at) {
                if !dwell.is_empty() {
                    assert!(!s.queue.idle, "still draining the dwell");
                }
                aborted = true;
                m.abort();
            }
        });
        let JobState::Failed(why) = &r.status.state else {
            panic!("{:?}", r.status.state)
        };
        println!("{dwell:?}: {why}; machine {}", m.state());
        assert!(why.contains("aborted"), "{why}");
        assert!(clk.elapsed(t0) < Duration::from_secs(at + 1), "{why}");
        let lines = if dwell.is_empty() { 1 } else { 2 };
        assert_eq!(r.status.read.lines, lines, "no line after the wait");
        assert!(targets(&m).iter().all(|(_, t)| *t == 0.0));
        // No fault, the queued dwell dropped, the flag consumed.
        assert_eq!(m.state(), State::Ready);
        assert!(m.queue_health().idle);
        assert!(!m.abort_raised(), "the job left the abort flag raised");
        down(m, sim);
    }
}

/// Review finding 1: a job ended by an abort inside `TEMPERATURE_WAIT`
/// leaves no abort behind: a later console set and wait (in range at once)
/// succeed and keep the target.
#[test]
fn console_wait_after_an_aborted_job_succeeds() {
    let (m, sim) = chamber_up(41);
    m.set_temperature("chamber_heat", 30.0).unwrap();
    let text = "TEMPERATURE_WAIT SENSOR=chamber MINIMUM=200\n";
    let clk = m.clock().clone();
    let t0 = clk.now();
    let mut aborted = false;
    let r = job(text).run(&m, |_s: &JobStatus| {
        if !aborted && clk.elapsed(t0) > Duration::from_secs(2) {
            aborted = true;
            m.abort();
        }
    });
    assert!(matches!(&r.status.state, JobState::Failed(w) if w.contains("aborted")));
    assert!(!m.abort_raised());
    let mut it = kiseki_gcode::Interpreter::default();
    it.run_line(
        &m,
        "SET_HEATER_TEMPERATURE HEATER=chamber_heat TARGET=40",
        1,
    )
    .unwrap();
    it.run_line(&m, "TEMPERATURE_WAIT SENSOR=chamber MAXIMUM=100", 2)
        .unwrap();
    assert!(
        targets(&m).contains(&("chamber_heat".into(), 40.0)),
        "{:?}",
        targets(&m)
    );
    down(m, sim);
}

/// Review finding 2: an abort during the drain of a dwell inside the
/// job's wait leaves no queue stop behind: the next wait and an M400 on
/// the console behave normally.
#[test]
fn drain_abort_leaves_no_queue_stop_for_the_next_drain() {
    let (m, sim) = chamber_up(43);
    let text = "G4 S5\nTEMPERATURE_WAIT SENSOR=chamber MINIMUM=200\n";
    let clk = m.clock().clone();
    let t0 = clk.now();
    let mut aborted = false;
    let r = job(text).run(&m, |_s: &JobStatus| {
        if !aborted && clk.elapsed(t0) > Duration::from_secs(1) {
            aborted = true;
            m.abort();
        }
    });
    assert!(matches!(&r.status.state, JobState::Failed(w) if w.contains("aborted")));
    assert!(clk.elapsed(t0) < Duration::from_secs(2), "the dwell ran on");
    assert_eq!(m.state(), State::Ready);
    let mut it = kiseki_gcode::Interpreter::default();
    it.run_line(&m, "TEMPERATURE_WAIT SENSOR=chamber MAXIMUM=100", 1)
        .unwrap();
    it.run_line(&m, "G4 P10", 2).unwrap();
    it.run_line(&m, "M400", 3).unwrap();
    it.run_line(&m, "TEMPERATURE_WAIT SENSOR=chamber MAXIMUM=100", 4)
        .unwrap();
    down(m, sim);
}

/// Review finding 5: an abort raised before an interpreter wait begins,
/// whose stop of queued motion fails the wait's drain, still ends the
/// wait as an aborted heat wait: every heater off, the flag consumed.
#[test]
fn abort_before_an_interpreter_wait_turns_heaters_off() {
    let (m, sim) = chamber_up(44);
    let clk = m.clock().clone();
    let mut it = kiseki_gcode::Interpreter::default();
    it.run_line(
        &m,
        "SET_HEATER_TEMPERATURE HEATER=chamber_heat TARGET=40",
        1,
    )
    .unwrap();
    it.run_line(&m, "G4 S5", 2).unwrap();
    // Let the dwell start, then abort with nothing polling: the motion
    // thread ends the dwell and records its stop.
    clk.sleep(Duration::from_millis(300));
    m.abort();
    clk.sleep(Duration::from_millis(800));
    let e = it
        .run_line(&m, "TEMPERATURE_WAIT SENSOR=chamber MAXIMUM=100", 3)
        .unwrap_err()
        .to_string();
    assert!(e.contains("aborted; every heater turned off"), "{e}");
    assert!(targets(&m).iter().all(|(_, t)| *t == 0.0));
    assert!(!m.abort_raised());
    assert_eq!(m.state(), State::Ready);
    down(m, sim);
}

/// Fix round: with the abort flag raised, a wait that fails to start for a
/// reason of its own (an unknown sensor) reports that reason, not
/// `aborted`.
#[test]
fn abort_raised_with_an_unknown_sensor_reports_the_name() {
    let (m, sim) = chamber_up(46);
    let mut it = kiseki_gcode::Interpreter::default();
    it.run_line(
        &m,
        "SET_HEATER_TEMPERATURE HEATER=chamber_heat TARGET=40",
        1,
    )
    .unwrap();
    m.abort();
    let e = it
        .run_line(&m, "TEMPERATURE_WAIT SENSOR=nosuch MAXIMUM=100", 2)
        .unwrap_err()
        .to_string();
    assert!(e.contains("no sensor `nosuch`"), "{e}");
    assert!(!e.contains("aborted"), "{e}");
    down(m, sim);
}

/// Review finding 4: with a daemon-like check that reports the abort too,
/// an abort during an interpreter wait reads `aborted`, not a doubled
/// `stopped (aborted ...)`; heaters off, the flag consumed, no fault.
#[test]
fn interpreter_wait_abort_with_a_check_reads_aborted() {
    let (m, sim) = chamber_up(45);
    let clk = m.clock().clone();
    let mark = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let mut it = kiseki_gcode::Interpreter::default();
    let mk = mark.clone();
    it.macro_check = Some(kiseki_gcode::MacroCheck(std::sync::Arc::new(move || {
        if mk.load(std::sync::atomic::Ordering::SeqCst) {
            Err("aborted (machine.abort)".into())
        } else {
            Ok(())
        }
    })));
    it.run_line(
        &m,
        "SET_HEATER_TEMPERATURE HEATER=chamber_heat TARGET=40",
        1,
    )
    .unwrap();
    let r = std::thread::scope(|sc| {
        let h = clk
            .spawn_scoped(sc, "wait", || {
                it.run_line(&m, "TEMPERATURE_WAIT SENSOR=chamber MINIMUM=200", 2)
                    .map_err(|e| e.to_string())
            })
            .unwrap();
        clk.sleep(Duration::from_secs(1));
        // The daemon's order: the mark, then the flag.
        mark.store(true, std::sync::atomic::Ordering::SeqCst);
        m.abort();
        h.join().unwrap()
    });
    let e = r.unwrap_err().to_string();
    assert!(e.contains("aborted; every heater turned off"), "{e}");
    assert!(!e.contains("stopped ("), "{e}");
    assert!(targets(&m).iter().all(|(_, t)| *t == 0.0));
    assert!(!m.abort_raised());
    assert_eq!(m.state(), State::Ready);
    down(m, sim);
}

// ------------------------------------------- heater builtins end to end

/// The chamber fixture with a test macro `CHECK_STATE` that echoes every
/// heater target and the standalone sensor's reading.
fn chamber_with_check(seed: u64) -> (Machine, SimPrinter) {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("job-chamber-check");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("top.kdl"),
        "format-version 1\ninclude \"trident-chamber-heat.kdl\"\n\
         gcode-macro \"CHECK_STATE\" {\n    gcode #\"\"\"\n\
         ECHO targets {printer.heaters.hotend.target} {printer.heaters.bed.target} {printer.heaters.chamber_heat.target}\n\
         ECHO chamber_heat {printer.heaters.chamber_heat.temp} chamber {printer.sensors.chamber.temp}\n\
         \"\"\"#\n}\n",
    )
    .unwrap();
    let cfg = PrinterConfig::load(
        dir.join("top.kdl"),
        &LoadOptions {
            board_dirs: vec![root().join("configs/boards")],
            include_dirs: vec![root().join("configs/sim")],
            ..Default::default()
        },
    )
    .unwrap_or_else(|e| panic!("{e}"));
    up(&cfg, seed)
}

/// The "End to end" acceptance row: named set, a wait on the heater's own
/// thermistor (takes virtual time), a wait on the standalone sensor at
/// ambient (in band at once), all-off; then a test macro, before the
/// end-of-file cleanup, sees every target at 0 and the heater still in
/// band.
#[test]
fn heater_commands_end_to_end() {
    let (m, sim) = chamber_with_check(51);
    let text = "SET_HEATER_TEMPERATURE HEATER=chamber_heat TARGET=45\n\
                TEMPERATURE_WAIT HEATER=chamber_heat MINIMUM=35 MAXIMUM=46\n\
                TEMPERATURE_WAIT SENSOR=chamber MINIMUM=20 MAXIMUM=30\n\
                TURN_OFF_HEATERS\n\
                CHECK_STATE\n";
    let clk = m.clock().clone();
    let t0 = clk.now();
    let mut first_wait: Option<(Duration, Duration)> = None;
    let mut temp_at_off = None;
    let r = job(text).run(&m, |s: &JobStatus| {
        let t = clk.elapsed(t0);
        if s.waiting.as_deref() == Some("waiting for heater chamber_heat") {
            let w = first_wait.get_or_insert((t, t));
            w.1 = t;
        }
        if s.waiting.as_deref() == Some("waiting for sensor chamber") {
            // The heater wait ended: its reading is in band now.
            temp_at_off = s
                .heaters
                .iter()
                .find(|h| h.name == "chamber_heat")
                .and_then(|h| h.temp);
        }
    });
    assert_eq!(r.status.state, JobState::Done, "{:?}", r.output);
    let (a, b) = first_wait.expect("the heater wait was seen");
    assert!(
        b - a > Duration::from_secs(2),
        "virtual time ran in the wait: {a:?}..{b:?}"
    );
    let t = temp_at_off.expect("a reading during the sensor wait");
    assert!((35.0..=46.0).contains(&t), "{t}");
    // The macro ran after TURN_OFF_HEATERS and before the cleanup.
    assert_eq!(r.output.len(), 2, "{:?}", r.output);
    assert_eq!(r.output[0], "targets 0 0 0", "{:?}", r.output);
    let w: Vec<f64> = r.output[1]
        .split_whitespace()
        .filter_map(|x| x.parse().ok())
        .collect();
    assert!(
        (35.0..=46.5).contains(&w[0]),
        "heater still warm: {:?}",
        r.output
    );
    assert!(
        (20.0..=30.0).contains(&w[1]),
        "chamber in band: {:?}",
        r.output
    );
    assert!(targets(&m).iter().all(|(_, t)| *t == 0.0));
    down(m, sim);
}

/// A cold standalone sensor crosses its range after a scheduled simulated
/// change; the heater reading stays outside that range all along (only
/// the selected source counts) and no heater target changes.
#[test]
fn cold_standalone_sensor_crosses_its_range_on_a_scheduled_change() {
    let (m, sim) = chamber_up(52);
    let th = sim.device(0).thermal();
    // The Manta's thermistor channels: TB, TH0, TH1, TH2; TH1 is `chamber`.
    let p = th.lock().unwrap().spec.channels[2]
        .plant
        .expect("chamber has a plant");
    let set = |v: f64| {
        let mut t = th.lock().unwrap();
        t.plants[p].sensor = v;
        t.plants[p].block = v;
    };
    set(5.0);
    let clk = m.clock().clone();
    clk.sleep(Duration::from_secs(1));
    let before = targets(&m);
    let text = "TEMPERATURE_WAIT SENSOR=chamber MINIMUM=40 MAXIMUM=60\n";
    let t0 = clk.now();
    let mut changed_at = None;
    let mut heater_temps = Vec::new();
    let r = job(text).run(&m, |s: &JobStatus| {
        let t = clk.elapsed(t0);
        if let Some(h) = s.heaters.iter().find(|h| h.name == "chamber_heat") {
            heater_temps.extend(h.temp);
        }
        if changed_at.is_none() && t > Duration::from_secs(5) {
            assert_eq!(s.waiting.as_deref(), Some("waiting for sensor chamber"));
            set(50.0);
            changed_at = Some(t);
        }
    });
    assert_eq!(r.status.state, JobState::Done, "{:?}", r.output);
    let took = clk.elapsed(t0);
    let at = changed_at.expect("the change was scheduled");
    assert!(
        took >= at && took < at + Duration::from_secs(2),
        "{at:?} {took:?}"
    );
    assert!(!heater_temps.is_empty());
    assert!(
        heater_temps.iter().all(|t| !(40.0..=60.0).contains(t)),
        "{heater_temps:?}"
    );
    assert_eq!(targets(&m), before, "a range wait sets no target");
    down(m, sim);
}
