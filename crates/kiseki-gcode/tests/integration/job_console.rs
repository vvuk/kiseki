// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Console lines given to a running job ([`JobHandle::inject`]), on the
//! simulated Ender 3 in virtual time: order, the job's result unchanged,
//! heater and fan changes at once, while paused, refusals, cancel with
//! lines waiting, modal state not leaking.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_gcode::job::{
    INJECT_BOUND, InjectError, Job, JobHandle, JobOptions, JobState, JobStatus,
};
use kiseki_gcode::testprint::{Heat, TestPrint, generate};
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::{Machine, MachineOptions, State};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn config() -> PrinterConfig {
    kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"),
            &LoadOptions {
                board_dirs: vec![root().join("configs/boards")],
                include_dirs: Vec::new(),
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

fn motors(m: &Machine, sim: &SimPrinter) -> Vec<i64> {
    let host: Vec<i64> = m.position().motors.iter().map(|x| x.usteps).collect();
    assert_eq!(sim.motor_steps(), host, "device and host disagree");
    host
}

type Answers = Arc<Mutex<Vec<(String, Result<Vec<String>, InjectError>)>>>;

/// Give `h` a line; its answer lands in `a`.
fn give(h: &JobHandle, a: &Answers, line: &str) {
    let (a, l) = (a.clone(), line.to_string());
    h.inject(line, Box::new(move |r| a.lock().unwrap().push((l, r))));
}

fn plain(seed: u64) -> (Vec<i64>, kiseki_gcode::Interpreter, usize) {
    let cfg = config();
    let (m, sim) = up(&cfg, seed);
    let r = job(&program()).run(&m, |_| {});
    assert_eq!(r.status.state, JobState::Done);
    let pos = motors(&m, &sim);
    down(m, sim);
    (pos, r.interpreter, r.output.len())
}

const REFUSED: &[&str] = &[
    "G28",
    "G1 X10",
    "G0 Z5",
    "G91",
    "G90",
    "G92 X0",
    "M82",
    "M83",
    "M84",
    "M18",
    "M17",
    "M400",
    "M999",
    "G4 P10",
    "M109 S200",
    "M190 S60",
    "SET_PRESSURE_ADVANCE ADVANCE=0.1",
    "FROBNICATE",
];

/// Lines given mid-print run in order, the refused ones change nothing,
/// and the job ends exactly where the same job without them ends (motors,
/// E, moves, modal state).
#[test]
fn console_lines_run_in_order_and_leave_the_job_unchanged() {
    let (want, want_it, want_out) = plain(7);
    let cfg = config();
    let (m, sim) = up(&cfg, 7);
    let text = program();
    let half = text.lines().count() / 2;
    let j = job(&text);
    let h = j.handle();
    let a: Answers = Arc::default();
    let mut given = 0;
    let r = j.run(&m, |s: &JobStatus| {
        // Two batches (each within the bound), the second a refresh later.
        if given == 0 && s.state == JobState::Running && s.read.lines > half {
            given = 1;
            give(&h, &a, "M105");
            for l in &REFUSED[..9] {
                give(&h, &a, l);
            }
        } else if given == 1 {
            given = 2;
            for l in &REFUSED[9..] {
                give(&h, &a, l);
            }
            give(&h, &a, "M114");
            give(&h, &a, "; a comment");
        }
    });
    assert_eq!(r.status.state, JobState::Done, "{:?}", r.output);
    let a = a.lock().unwrap();
    let order: Vec<&str> = a.iter().map(|(l, _)| l.as_str()).collect();
    let mut expect = vec!["M105"];
    expect.extend_from_slice(REFUSED);
    expect.extend_from_slice(&["M114", "; a comment"]);
    assert_eq!(order, expect);
    assert!(a[0].1.as_ref().unwrap()[0].contains("T:"), "{:?}", a[0]);
    for (l, res) in &a[1..=REFUSED.len()] {
        assert!(matches!(res, Err(InjectError::Refused(_))), "{l}: {res:?}");
    }
    let m114 = &a[REFUSED.len() + 1].1;
    assert!(m114.as_ref().unwrap()[0].starts_with("X:"), "{m114:?}");
    assert_eq!(a[REFUSED.len() + 2].1, Ok(Vec::new()));
    assert_eq!(motors(&m, &sim), want);
    let it = &r.interpreter;
    assert_eq!(it.e, want_it.e);
    assert_eq!(it.moves, want_it.moves);
    assert_eq!(it.lines, want_it.lines);
    assert_eq!(
        (it.absolute, it.relative_e, it.offset, it.feed),
        (
            want_it.absolute,
            want_it.relative_e,
            want_it.offset,
            want_it.feed
        )
    );
    // Nothing the console sent shows in the job's output.
    assert_eq!(r.output.len(), want_out, "{:?}", r.output);
    assert_eq!(m.state(), State::Ready);
    down(m, sim);
}

/// M106 and M104 from the console mid-print act at once, not after the
/// motion queued ahead (about 2 s here).
#[test]
fn heater_and_fan_changes_act_at_once() {
    let cfg = config();
    let (m, sim) = up(&cfg, 9);
    let text = program();
    // After the file's last fan change has run (a change the job queued
    // before the console line still applies when print time reaches it).
    let last_fan = text.lines().position(|l| l == "M106 S255").unwrap() + 1;
    let j = job(&text);
    let h = j.handle();
    let a: Answers = Arc::default();
    let clk = m.clock().clone();
    let mut given = None;
    let mut seen = None;
    let r = j.run(&m, |s: &JobStatus| {
        if given.is_none()
            && s.state == JobState::Running
            && s.done.lines > last_fan
            && s.queue.ahead > Duration::from_millis(500)
        {
            assert!(s.queue.ahead > Duration::from_millis(500), "{:?}", s.queue);
            given = Some(clk.now());
            give(&h, &a, "M106 S77");
            give(&h, &a, "M104 S215");
        }
        if seen.is_none() && a.lock().unwrap().len() == 2 {
            let fan = m.fans().into_iter().find(|f| f.name == "part").unwrap();
            let hot = m
                .temperatures()
                .into_iter()
                .find(|t| t.name == "hotend")
                .unwrap();
            seen = Some((clk.now(), fan.duty, hot.target));
        }
    });
    assert_eq!(r.status.state, JobState::Done, "{:?}", r.output);
    let a = a.lock().unwrap();
    assert!(a.iter().all(|(_, r)| r.is_ok()), "{a:?}");
    let (t, duty, target) = seen.unwrap();
    let lag = t.saturating_duration_since(given.unwrap());
    assert!(lag <= Duration::from_millis(250), "{lag:?}");
    assert!((duty - 77.0 / 255.0).abs() < 1e-6, "{duty}");
    assert_eq!(target, 215.0);
    down(m, sim);
}

/// While printing, a hotend target below the extrusion minimum is refused
/// (the next extruding move would fault the machine); paused, it is
/// allowed, as are fan changes and M114; moves stay refused. Resumed with
/// the hotend set back, the job ends where the plain job ends.
#[test]
fn paused_job_takes_console_lines_and_resumes_unchanged() {
    let (want, _, _) = plain(7);
    let cfg = config();
    let (m, sim) = up(&cfg, 7);
    let text = program();
    let half = text.lines().count() / 2;
    let j = job(&text);
    let h = j.handle();
    let a: Answers = Arc::default();
    let (mut step, mut at_pause) = (0, None);
    let r = j.run(&m, |s: &JobStatus| match step {
        0 if s.state == JobState::Running && s.read.lines > half => {
            step = 1;
            give(&h, &a, "M104 S100");
            h.pause();
        }
        1 if s.state == JobState::Paused => {
            step = 2;
            at_pause = Some(m.position().toolhead);
            give(&h, &a, "M104 S150");
            give(&h, &a, "M106 S255");
            give(&h, &a, "G1 X0");
            give(&h, &a, "M114");
        }
        2 if a.lock().unwrap().len() == 5 => {
            step = 3;
            assert_eq!(
                m.temperatures()
                    .into_iter()
                    .find(|t| t.name == "hotend")
                    .unwrap()
                    .target,
                150.0
            );
            give(&h, &a, "M104 S205");
        }
        3 if a.lock().unwrap().len() == 6 => {
            step = 4;
            assert_eq!(m.position().toolhead, at_pause.unwrap());
            h.resume();
        }
        _ => {}
    });
    assert_eq!(r.status.state, JobState::Done, "{:?}", r.output);
    let a = a.lock().unwrap();
    assert!(
        matches!(&a[0].1, Err(InjectError::Refused(e)) if e.contains("extrusion minimum")),
        "{:?}",
        a[0]
    );
    assert_eq!(a[1].1, Ok(Vec::new()), "{:?}", a[1]);
    assert_eq!(a[2].1, Ok(Vec::new()));
    assert!(matches!(a[3].1, Err(InjectError::Refused(_))), "{:?}", a[3]);
    assert!(a[4].1.as_ref().unwrap()[0].starts_with("X:"));
    assert_eq!(a[5].1, Ok(Vec::new()));
    assert_eq!(motors(&m, &sim), want);
    down(m, sim);
}

/// A cancel with lines waiting: they are answered `Cancelled`, and a line
/// given after the job ended too; the bound answers `Busy`; a drop
/// answers each waiting line.
#[test]
fn cancel_bound_and_drop_answer_every_line() {
    let cfg = config();
    let (m, sim) = up(&cfg, 8);
    let text = program();
    let half = text.lines().count() / 2;
    let j = job(&text);
    let h = j.handle();
    let a: Answers = Arc::default();
    let mut given = false;
    let r = j.run(&m, |s: &JobStatus| {
        if !given && s.state == JobState::Running && s.read.lines > half {
            given = true;
            for _ in 0..INJECT_BOUND + 1 {
                give(&h, &a, "M105");
            }
            assert_eq!(h.injected_waiting(), INJECT_BOUND);
            assert_eq!(h.drop_injected("dropped by the test"), INJECT_BOUND);
            give(&h, &a, "M106 S10");
            h.cancel();
        }
    });
    assert_eq!(r.status.state, JobState::Cancelled);
    give(&h, &a, "M105");
    let a = a.lock().unwrap();
    assert_eq!(a.len(), INJECT_BOUND + 3);
    assert!(matches!(a[0].1, Err(InjectError::Busy(_))), "{:?}", a[0]);
    for (_, r) in &a[1..=INJECT_BOUND] {
        assert_eq!(
            r,
            &Err(InjectError::Cancelled("dropped by the test".into()))
        );
    }
    assert!(
        matches!(&a[INJECT_BOUND + 1].1, Err(InjectError::Cancelled(e)) if e.contains("cancelled"))
    );
    assert!(
        matches!(&a[INJECT_BOUND + 2].1, Err(InjectError::Cancelled(e)) if e.contains("ended"))
    );
    // The fan line never ran: every fan off after the cancel.
    assert!(m.fans().iter().all(|f| f.duty == 0.0), "{:?}", m.fans());
    down(m, sim);
}

fn hotend_target(m: &Machine) -> f64 {
    m.temperatures()
        .into_iter()
        .find(|t| t.name == "hotend")
        .unwrap()
        .target
}

/// A console M104 during the file's M109 changes what the wait waits for
/// (it follows the live target), and the job then prints at the console's
/// temperature until the file sets one again (PROPOSED, section 16
/// "Console targets during a file's wait"). A target below the extrusion
/// minimum (S0 included) is refused during the wait, as while printing:
/// the wait neither hangs nor ends cold.
#[test]
fn console_target_during_the_files_wait_is_followed() {
    let cfg = config();
    let (m, sim) = up(&cfg, 11);
    let j = job(&program());
    let h = j.handle();
    let a: Answers = Arc::default();
    let (mut given, mut after) = (false, None);
    let r = j.run(&m, |s: &JobStatus| {
        if !given && s.waiting.as_deref() == Some("heating hotend") {
            given = true;
            give(&h, &a, "M104 S0");
            give(&h, &a, "M104 S150");
            give(&h, &a, "M104 S195");
        }
        if given && after.is_none() && s.waiting.is_none() && a.lock().unwrap().len() == 3 {
            after = Some(hotend_target(&m));
        }
    });
    assert_eq!(r.status.state, JobState::Done, "{:?}", r.output);
    let a = a.lock().unwrap();
    for i in 0..2 {
        assert!(
            matches!(&a[i].1, Err(InjectError::Refused(e)) if e.contains("extrusion minimum")),
            "{:?}",
            a[i]
        );
    }
    assert_eq!(a[2].1, Ok(Vec::new()));
    // The wait ended on the console's target and the job went on at it.
    assert_eq!(after, Some(195.0));
    down(m, sim);
}

/// Paused inside the file's M109, a cooling target is allowed (as paused
/// anywhere); resumed, the wait follows it, and the first extruding move
/// is refused at queue time: the job fails, nothing is extruded cold, the
/// machine is not faulted. A console `M104 S0` while paused there ends the
/// job `failed` ("turned off while waiting") on resume.
#[test]
fn cooling_while_paused_in_the_files_wait_fails_the_job_cleanly() {
    for (line, why) in [("M104 S150", "extru"), ("M104 S0", "turned off")] {
        let cfg = config();
        let (m, sim) = up(&cfg, 12);
        let j = job(&program());
        let h = j.handle();
        let a: Answers = Arc::default();
        let mut step = 0;
        let r = j.run(&m, |s: &JobStatus| match step {
            0 if s.waiting.as_deref() == Some("heating hotend") => {
                step = 1;
                h.pause();
            }
            1 if s.state == JobState::Paused => {
                step = 2;
                give(&h, &a, line);
            }
            2 if a.lock().unwrap().len() == 1 => {
                step = 3;
                h.resume();
            }
            _ => {}
        });
        assert_eq!(a.lock().unwrap()[0].1, Ok(Vec::new()), "{line}");
        assert!(
            matches!(&r.status.state, JobState::Failed(e) if e.contains(why)),
            "{line}: {:?}",
            r.status.state
        );
        assert!(
            !matches!(m.state(), State::Faulted(_)),
            "{line}: {:?}",
            m.state()
        );
        // Nothing extruded: the E motor never stepped.
        let e = cfg
            .steppers
            .iter()
            .position(|s| s.name == "extruder")
            .expect("extruder stepper");
        assert_eq!(motors(&m, &sim)[e], 0, "{line}");
        down(m, sim);
    }
}

/// A console M140 S0 during the file's M190 ends the job `failed`, at
/// once, rather than waiting for a bed that will not heat.
#[test]
fn bed_turned_off_during_the_files_wait_fails_the_job() {
    let cfg = config();
    let (m, sim) = up(&cfg, 13);
    let j = job(&program());
    let h = j.handle();
    let a: Answers = Arc::default();
    let mut given = false;
    let r = j.run(&m, |s: &JobStatus| {
        if !given && s.waiting.as_deref() == Some("heating bed") {
            given = true;
            give(&h, &a, "M140 S0");
        }
    });
    assert_eq!(a.lock().unwrap()[0].1, Ok(Vec::new()));
    assert!(
        matches!(&r.status.state, JobState::Failed(e) if e.contains("turned off")),
        "{:?}",
        r.status.state
    );
    down(m, sim);
}

/// Lines still waiting at the moment of a halt (the emergency stop's
/// order: halt, then drop): each line is answered exactly once, none runs
/// after the halt, and no heater target or fan is set after it. Without
/// the drop (a line the runner takes between the halt and the drop) the
/// faulted machine refuses it (`Failed`), with the same outcome. Given
/// from the job's status callback, which runs on the runner thread, so the
/// lines are certainly waiting when the halt comes.
#[test]
fn lines_waiting_at_a_halt_are_answered_once_and_never_run() {
    for drop in [true, false] {
        let cfg = config();
        let (m, sim) = up(&cfg, 14);
        let text = program();
        let half = text.lines().count() / 2;
        let j = job(&text);
        let h = j.handle();
        let a: Answers = Arc::default();
        let mut given = false;
        let r = j.run(&m, |s: &JobStatus| {
            if !given && s.state == JobState::Running && s.read.lines > half {
                given = true;
                give(&h, &a, "M104 S230");
                give(&h, &a, "M140 S70");
                give(&h, &a, "M106 S200");
                give(&h, &a, "M105");
                m.halt("estop by the test");
                give(&h, &a, "M104 S240");
                if drop {
                    assert_eq!(h.drop_injected("emergency stop"), 5);
                }
            }
        });
        assert!(
            matches!(r.status.state, JobState::Failed(_)),
            "{:?}",
            r.status.state
        );
        // Lines given after the job's end are answered at once too.
        give(&h, &a, "M104 S250");
        let a = a.lock().unwrap();
        let lines: Vec<&str> = a.iter().map(|(l, _)| l.as_str()).collect();
        assert_eq!(
            lines,
            [
                "M104 S230",
                "M140 S70",
                "M106 S200",
                "M105",
                "M104 S240",
                "M104 S250"
            ],
            "drop {drop}: each line answered exactly once, in order"
        );
        for (l, res) in a.iter() {
            let ok = match res {
                Err(InjectError::Cancelled(_)) => true,
                // Taken by the runner after the halt: the machine refuses.
                Err(InjectError::Failed(_)) => !drop,
                // M105 only reads.
                Ok(_) => !drop && l == "M105",
                _ => false,
            };
            assert!(ok, "drop {drop}: {l}: {res:?}");
        }
        assert!(
            m.temperatures().iter().all(|t| t.target <= 0.0),
            "drop {drop}: {:?}",
            m.temperatures()
        );
        assert!(
            m.fans().iter().all(|f| f.duty == 0.0),
            "drop {drop}: {:?}",
            m.fans()
        );
        assert!(matches!(m.state(), State::Faulted(_)), "{:?}", m.state());
        down(m, sim);
    }
}

// ------------------------------------------------------- heater builtins

/// The heater-command fixture (`configs/sim/trident-chamber-heat.kdl`).
fn chamber_up(seed: u64) -> (Machine, SimPrinter) {
    let cfg = PrinterConfig::load(
        root().join("configs/sim/trident-chamber-heat.kdl"),
        &LoadOptions {
            board_dirs: vec![root().join("configs/boards")],
            include_dirs: Vec::new(),
            ..Default::default()
        },
    )
    .unwrap();
    up(&cfg, seed)
}

fn target_of(m: &Machine, name: &str) -> f64 {
    m.temperatures()
        .into_iter()
        .find(|h| h.name == name)
        .unwrap()
        .target
}

/// Injected heater builtins while the job prints and while it is paused:
/// a named set acts at once, under the extrusion minimum it is refused for
/// the extruder's heater; all-off is refused while printing (nothing
/// changes, the message says pause or cancel) and acts when paused; an
/// injected range wait is refused in both. The same rules for the lines a
/// console macro yields.
#[test]
fn injected_heater_builtins_follow_the_extrusion_guard() {
    let (m, sim) = chamber_up(41);
    let min = m.config().extruder.as_ref().unwrap().min_extrude_temp;
    assert!(min > 0.0);
    m.set_temperature("hotend", min + 20.0).unwrap();
    // Dwells keep the job printing for a while, a line at a time.
    let text: String = (0..40).map(|_| "G4 S1\n").collect();
    let j = job(&text);
    let h = j.handle();
    let a: Answers = Arc::default();
    let mut step = 0;
    let mut checked = Vec::new();
    let r = j.run(&m, |s: &JobStatus| {
        let n = a.lock().unwrap().len();
        match step {
            0 if s.state == JobState::Running && s.read.lines > 3 => {
                give(
                    &h,
                    &a,
                    "SET_HEATER_TEMPERATURE HEATER=chamber_heat TARGET=40",
                );
                give(
                    &h,
                    &a,
                    &format!("SET_HEATER_TEMPERATURE HEATER=hotend TARGET={}", min - 1.0),
                );
                give(&h, &a, "TURN_OFF_HEATERS");
                give(&h, &a, "TEMPERATURE_WAIT SENSOR=chamber MAXIMUM=100");
                step = 1;
            }
            1 if n == 4 => {
                // Effects seen right after the answers, before the motion
                // queued ahead has run.
                checked.push((target_of(&m, "chamber_heat"), target_of(&m, "hotend")));
                h.pause();
                step = 2;
            }
            2 if s.state == JobState::Paused => {
                give(&h, &a, "TEMPERATURE_WAIT HEATER=chamber_heat MINIMUM=0");
                give(&h, &a, "TURN_OFF_HEATERS");
                step = 3;
            }
            3 if n == 6 => {
                checked.push((target_of(&m, "chamber_heat"), target_of(&m, "hotend")));
                h.cancel();
                step = 4;
            }
            _ => {}
        }
    });
    assert_eq!(r.status.state, JobState::Cancelled);
    let a = a.lock().unwrap();
    let res: Vec<_> = a.iter().map(|(_, r)| r.clone()).collect();
    assert_eq!(res[0], Ok(Vec::new()), "{a:?}");
    for (i, want) in [
        (1, "below the extrusion minimum"),
        (
            2,
            "TURN_OFF_HEATERS while the job prints: heater `hotend` at 0 °C is below the extrusion minimum",
        ),
        (3, "TEMPERATURE_WAIT waits: not from the console"),
        (4, "TEMPERATURE_WAIT waits: not from the console"),
    ] {
        match &res[i] {
            Err(InjectError::Refused(e)) => assert!(e.contains(want), "{i}: {e}"),
            r => panic!("{i}: {r:?}"),
        }
    }
    if let Err(InjectError::Refused(e)) = &res[2] {
        assert!(e.contains("pause the job first, or cancel it"), "{e}");
    }
    assert_eq!(res[5], Ok(Vec::new()), "all-off when paused");
    // Printing: chamber_heat set at once, hotend unchanged by both refusals.
    assert_eq!(checked[0], (40.0, min + 20.0));
    // Paused: everything off.
    assert_eq!(checked[1], (0.0, 0.0));
    down(m, sim);
}

/// The same rules for a console macro's yielded lines: a named set passes,
/// the refused all-off ends the macro with its location and changes nothing.
#[test]
fn a_console_macro_yielding_heater_builtins_obeys_the_guard() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("job-console-heater-macro");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("top.kdl"),
        "format-version 1\ninclude \"trident-chamber-heat.kdl\"\n\
         gcode-macro \"WARM\" {\n    gcode \"SET_HEATER_TEMPERATURE HEATER={\\\"chamber_heat\\\"} TARGET={30 + 5}\\nTURN_OFF_HEATERS\"\n}\n",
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
    let (m, sim) = up(&cfg, 42);
    m.set_temperature("hotend", 220.0).unwrap();
    let text: String = (0..20).map(|_| "G4 S1\n").collect();
    let j = job(&text);
    let h = j.handle();
    let a: Answers = Arc::default();
    let mut step = 0;
    let r = j.run(&m, |s: &JobStatus| {
        if step == 0 && s.state == JobState::Running && s.read.lines > 3 {
            give(&h, &a, "WARM");
            step = 1;
        } else if step == 1 && a.lock().unwrap().len() == 1 {
            h.cancel();
            step = 2;
        }
    });
    assert_eq!(r.status.state, JobState::Cancelled);
    let a = a.lock().unwrap();
    match &a[0].1 {
        Err(InjectError::Refused(e)) => {
            assert!(
                e.contains("WARM") && e.contains("TURN_OFF_HEATERS while the job prints"),
                "{e}"
            );
        }
        r => panic!("{r:?}"),
    }
    down(m, sim);
}

/// OM0 (`docs/proposals/api-object-model-proposal.md` section 7.2): a console macro
/// reads the job's real state in the model's words, `running` while the
/// job runs and `paused` during a pause, and the renamed names read live.
#[test]
fn a_console_macro_reads_the_jobs_real_state() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("job-console-job-state");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("top.kdl"),
        "format-version 1\ninclude \"trident-chamber-heat.kdl\"\n\
         gcode-macro \"JS\" {\n    gcode \"ECHO job {printer.job.state} {printer.machine.state} {printer.toolhead.nozzle_diameter} {printer.motion.velocity > 0}\"\n}\n",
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
    let nozzle = cfg.extruder.as_ref().unwrap().nozzle_diameter;
    let (m, sim) = up(&cfg, 43);
    let text: String = (0..30).map(|_| "G4 S1\n").collect();
    let j = job(&text);
    let h = j.handle();
    let a: Answers = Arc::default();
    let mut step = 0;
    let r = j.run(&m, |s: &JobStatus| {
        let n = a.lock().unwrap().len();
        match step {
            0 if s.state == JobState::Running && s.read.lines > 3 => {
                give(&h, &a, "JS");
                step = 1;
            }
            1 if n == 1 => {
                h.pause();
                step = 2;
            }
            2 if s.state == JobState::Paused => {
                give(&h, &a, "JS");
                step = 3;
            }
            3 if n == 2 => {
                h.cancel();
                step = 4;
            }
            _ => {}
        }
    });
    assert_eq!(r.status.state, JobState::Cancelled);
    let a = a.lock().unwrap();
    let out: Vec<String> = a
        .iter()
        .map(|(_, r)| r.as_ref().unwrap_or_else(|e| panic!("{e:?}")).join("|"))
        .collect();
    assert_eq!(
        out,
        [
            format!("job running ready {nozzle} true"),
            format!("job paused ready {nozzle} true"),
        ],
        "{a:?}"
    );
    down(m, sim);
}
