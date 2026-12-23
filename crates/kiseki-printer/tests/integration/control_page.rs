// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The control page's typed methods (`machine.jog`, `heater.set_target`,
//! `heater.off_all`, `fan.set`) on the simulated Ender 3 config, in
//! virtual time, through in-process clients
//!.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_api::{
    ApiError, Call, ErrorCode, FanSetParams, GcodeRunParams, HeaterCalibrateParams,
    HeaterSetTargetParams, HomeParams, JobStartParams, JogParams, OutputResult, StateDoc, Summary,
};
use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_gcode::testprint::{Heat, TestPrint, generate};
use kiseki_machine::sim::SimOptions;
use kiseki_printer::{Daemon, DaemonOptions, LocalClient, SimSlot};
use kiseki_time::Clock;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

fn config() -> PrinterConfig {
    kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../configs/printers/ender3-skr-mini-test-fixture.kdl"),
            &LoadOptions {
                board_dirs: Vec::new(),
                ..Default::default()
            },
        )
        .unwrap(),
    )
}

static DIRS: AtomicU32 = AtomicU32::new(0);

struct Rig {
    clock: Clock,
    daemon: Option<Daemon>,
    sim: SimSlot,
    dir: PathBuf,
}

impl Rig {
    fn up(seed: u64, files: &[(&str, &str)]) -> (Rig, LocalClient) {
        let dir = std::env::temp_dir().join(format!(
            "kiseki-printer-control-page-{}-{}",
            std::process::id(),
            DIRS.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (name, text) in files {
            std::fs::write(dir.join(name), text).unwrap();
        }
        let clock = kiseki_time::World::new(seed);
        let (source, sim) = kiseki_printer::sim_source(SimOptions {
            clock: Some(clock.clone()),
            seed,
            start: Some([100.0, 100.0, 10.0]),
            ..SimOptions::default()
        });
        // A calibration here never writes beside the example config.
        let mut cfg = config();
        cfg.saved_data = dir.join("saved-data.kdl");
        let mut opts = DaemonOptions::new("ender3-skr-mini-test-fixture", Ok(cfg), source, &dir);
        opts.job_status_interval = Duration::from_millis(100);
        let daemon = Daemon::spawn(&clock, opts).unwrap();
        let r = Rig {
            clock,
            daemon: Some(daemon),
            sim,
            dir,
        };
        let c = r.daemon.as_ref().unwrap().handle().client();
        let d = wait(&c, 30, |d| d.summary != Summary::Connecting);
        assert_eq!(d.summary, Summary::Idle, "{d:?}");
        (r, c)
    }

    fn toolhead(&self) -> [f64; 3] {
        self.sim.lock().unwrap().as_ref().unwrap().toolhead()
    }

    fn sleep(&self, ms: u64) {
        self.clock.sleep(Duration::from_millis(ms));
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        if let Some(d) = self.daemon.take() {
            if std::thread::panicking() {
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| d.shutdown()));
            } else {
                d.shutdown();
            }
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn wait(c: &LocalClient, secs: u64, pred: impl FnMut(&StateDoc) -> bool) -> StateDoc {
    match c.wait_state(Duration::from_secs(secs), pred) {
        Some(d) => d,
        None => panic!("state not reached within {secs} s: {:#?}", c.state()),
    }
}

fn gcode(c: &LocalClient, line: &str) -> Result<serde_json::Value, ApiError> {
    c.call(Call::GcodeRun(GcodeRunParams { line: line.into() }))
}

fn jog(
    c: &LocalClient,
    x: Option<f64>,
    y: Option<f64>,
    z: Option<f64>,
    e: Option<f64>,
) -> Result<OutputResult, ApiError> {
    c.call_within(
        Call::MachineJog(JogParams {
            x,
            y,
            z,
            e,
            speed: None,
        }),
        Duration::from_secs(60),
    )
    .map(|v| serde_json::from_value(v).unwrap())
}

fn set_target(c: &LocalClient, heater: &str, target: f64) -> Result<serde_json::Value, ApiError> {
    c.call(Call::HeaterSetTarget(HeaterSetTargetParams {
        heater: heater.into(),
        target,
    }))
}

fn fan(c: &LocalClient, name: &str, duty: f64) -> Result<serde_json::Value, ApiError> {
    c.call(Call::FanSet(FanSetParams {
        fan: name.into(),
        duty,
    }))
}

fn target(c: &LocalClient, heater: &str) -> f64 {
    c.state()
        .unwrap()
        .heaters
        .iter()
        .find(|h| h.name == heater)
        .unwrap()
        .target
}

fn near(a: [f64; 3], b: [f64; 3]) -> bool {
    (0..3).all(|i| (a[i] - b[i]).abs() < 0.01)
}

#[test]
fn jog_moves_homed_axes_inside_the_limits_only() {
    let (r, c) = Rig::up(31, &[]);
    c.call(Call::MachineEnable).unwrap();
    // Unhomed: refused, nothing moved.
    let before = r.toolhead();
    let e = jog(&c, Some(10.0), None, None, None).unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e:?}");
    assert!(e.message.contains("homed"), "{e:?}");
    assert!(near(r.toolhead(), before));
    // No distance: a bad request.
    let e = jog(&c, None, None, None, None).unwrap_err();
    assert_eq!(e.code, ErrorCode::BadRequest, "{e:?}");
    // A speed that is not finite and above 0: the jog's own check, before
    // any look at the machine (so even unhomed).
    for speed in [0.0, -1.0] {
        let e = c
            .call(Call::MachineJog(JogParams {
                x: Some(1.0),
                y: None,
                z: None,
                e: None,
                speed: Some(speed),
            }))
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::BadRequest, "{speed}: {e:?}");
        assert!(e.message.contains("speed must be finite"), "{e:?}");
    }

    c.call(Call::MachineHome(HomeParams::default())).unwrap();
    gcode(&c, "G1 X100 Y100 Z10 F6000").unwrap();
    let p0 = r.toolhead();
    jog(&c, Some(10.0), Some(-5.0), Some(1.0), None).unwrap();
    let p1 = r.toolhead();
    assert!(
        near(p1, [p0[0] + 10.0, p0[1] - 5.0, p0[2] + 1.0]),
        "{p0:?} -> {p1:?}"
    );
    let d = c.state().unwrap();
    let pos = d.machine.unwrap().position;
    assert!((pos[0].unwrap() - p1[0]).abs() < 0.01, "{pos:?}");

    // Outside the limits (Z below 0): refused, nothing moved.
    let e = jog(&c, None, None, Some(-50.0), None).unwrap_err();
    assert!(
        e.message.contains("limit") || e.message.contains("outside"),
        "{e:?}"
    );
    assert!(near(r.toolhead(), p1));
    // X past its maximum (235) together with a valid Y: nothing moves.
    let e = jog(&c, Some(200.0), Some(1.0), None, None).unwrap_err();
    assert!(
        e.message.contains("limit") || e.message.contains("outside"),
        "{e:?}"
    );
    assert!(near(r.toolhead(), p1));

    // A cold extruder: E refused.
    let e = jog(&c, None, None, None, Some(5.0)).unwrap_err();
    assert!(
        e.message.contains("extru") || e.message.contains("cold"),
        "{e:?}"
    );

    // The console's modal state is untouched: G91 stays relative, G90
    // stays absolute, around a jog.
    gcode(&c, "G91").unwrap();
    jog(&c, Some(-10.0), None, None, None).unwrap();
    let p2 = r.toolhead();
    gcode(&c, "G1 X2 F3000").unwrap();
    assert!(
        near(r.toolhead(), [p2[0] + 2.0, p2[1], p2[2]]),
        "{:?}",
        r.toolhead()
    );
    gcode(&c, "G90").unwrap();
    jog(&c, Some(5.0), None, None, None).unwrap();
    gcode(&c, "G1 X50 F3000").unwrap();
    assert!((r.toolhead()[0] - 50.0).abs() < 0.01, "{:?}", r.toolhead());
}

#[test]
fn jog_ignores_the_gcode_offset() {
    let (r, c) = Rig::up(32, &[]);
    c.call(Call::MachineEnable).unwrap();
    c.call(Call::MachineHome(HomeParams::default())).unwrap();
    gcode(&c, "G1 X100 Y100 Z10 F6000").unwrap();
    gcode(&c, "SET_GCODE_OFFSET Z=0.5").unwrap();
    let p0 = r.toolhead();
    jog(&c, None, None, Some(1.0), None).unwrap();
    assert!(
        near(r.toolhead(), [p0[0], p0[1], p0[2] + 1.0]),
        "{p0:?} -> {:?}",
        r.toolhead()
    );
}

#[test]
fn heater_and_fan_methods_idle() {
    let (r, c) = Rig::up(33, &[]);
    // Above max-target (260): refused, the target unchanged.
    let e = set_target(&c, "hotend", 300.0).unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e:?}");
    assert_eq!(target(&c, "hotend"), 0.0);
    let e = set_target(&c, "nozzle", 50.0).unwrap_err();
    assert!(e.message.contains("nozzle"), "{e:?}");
    set_target(&c, "hotend", 50.0).unwrap();
    set_target(&c, "bed", 40.0).unwrap();
    assert_eq!(target(&c, "hotend"), 50.0);
    assert_eq!(target(&c, "bed"), 40.0);

    fan(&c, "part", 0.5).unwrap();
    let d = c.state().unwrap();
    let part = d.fans.iter().find(|f| f.name == "part").unwrap();
    assert!((part.duty - 0.5).abs() < 0.01, "{part:?}");
    assert!(fan(&c, "part", 1.5).is_err());
    assert!(fan(&c, "nope", 0.5).is_err());

    let v = c.call(Call::HeaterOffAll).unwrap();
    let out: OutputResult = serde_json::from_value(v).unwrap();
    assert!(out.output.is_empty(), "{out:?}");
    assert_eq!(target(&c, "hotend"), 0.0);
    assert_eq!(target(&c, "bed"), 0.0);
    r.sleep(100);
}

#[test]
fn heater_methods_during_a_print_and_after_a_stop() {
    let program = generate(&TestPrint {
        layers: 1,
        centre: [110.0, 110.0],
        radius: 8.0,
        chord: 0.4,
        heat: Some(Heat {
            bed: 50.0,
            hotend: 205.0,
        }),
    });
    let (r, c) = Rig::up(34, &[("ring.gcode", &program)]);
    c.call(Call::MachineEnable).unwrap();
    c.call(Call::MachineHome(HomeParams::default())).unwrap();
    c.call(Call::JobStart(JobStartParams {
        file: "ring.gcode".into(),
        run: None,
    }))
    .unwrap();
    // Once the file's own targets are set (M140, M104 at 155 °C, then it
    // waits for the bed).
    wait(&c, 60, |d| {
        d.job
            .as_ref()
            .and_then(|j| j.waiting.as_deref())
            .is_some_and(|w| w.starts_with("heating"))
    });
    let hot = target(&c, "hotend");
    assert_eq!(hot, 155.0);
    // Actions apart from the job's lines (K-683): a higher bed target, a
    // fan.
    set_target(&c, "bed", 55.0).unwrap();
    assert_eq!(target(&c, "bed"), 55.0);
    fan(&c, "part", 0.25).unwrap();
    // Already below the extrusion minimum (170): a lower target is not a
    // crossing, so it is taken (decision of 2026-12-12); back again.
    set_target(&c, "hotend", 100.0).unwrap();
    assert_eq!(target(&c, "hotend"), 100.0);
    set_target(&c, "hotend", hot).unwrap();
    assert_eq!(target(&c, "hotend"), hot);
    // Above max-target: refused at intake.
    let e = set_target(&c, "hotend", 261.0).unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e:?}");
    assert!(e.message.contains("(its max-target)"), "{e:?}");
    assert_eq!(target(&c, "hotend"), hot);
    // Every heater off while printing: refused at intake, not idle (user
    // decision 2026-12-07); nothing changed.
    let e = c.call(Call::HeaterOffAll).unwrap_err();
    assert_eq!(
        (e.code, e.summary),
        (ErrorCode::State, Some(Summary::Printing)),
        "{e:?}"
    );
    assert!(
        e.message.contains("only while the printer is idle"),
        "{e:?}"
    );
    assert_eq!(target(&c, "hotend"), hot);
    // Moves are refused during a job.
    let e = jog(&c, Some(1.0), None, None, None).unwrap_err();
    assert_eq!(
        (e.code, e.summary),
        (ErrorCode::State, Some(Summary::Printing)),
        "{e:?}"
    );

    // An emergency stop: latched; a target is refused, and so is all off
    // (the stop turned every heater off already, and says so).
    c.call(Call::Estop).unwrap();
    wait(&c, 10, |d| d.summary == Summary::Faulted);
    let e = set_target(&c, "bed", 40.0).unwrap_err();
    assert_eq!(e.code, ErrorCode::State, "{e:?}");
    let e = c.call(Call::HeaterOffAll).unwrap_err();
    assert_eq!(e.code, ErrorCode::State, "{e:?}");
    assert!(e.message.contains("every heater is off already"), "{e:?}");
    assert!(c.state().unwrap().heaters.iter().all(|h| h.target == 0.0));
    let e = fan(&c, "part", 0.5).unwrap_err();
    assert_eq!(e.code, ErrorCode::State, "{e:?}");
    r.sleep(100);
}

/// Seconds any simulated heater output of the main device has been on.
fn heater_on_secs(r: &Rig) -> f64 {
    let g = r.sim.lock().unwrap();
    let th = g.as_ref().unwrap().device(0).thermal();
    let t = th.lock().unwrap();
    t.heater_on_secs.iter().sum()
}

/// How long an `estop` sent 0.5 s into a homing takes to be answered,
/// with or without a `heater.off_all` in front of it.
fn estop_delay_during_homing(seed: u64, off_all_first: bool) -> f64 {
    let (r, c) = Rig::up(seed, &[]);
    c.call(Call::MachineEnable).unwrap();
    let home = c.send(Call::MachineHome(HomeParams::default()));
    r.sleep(500);
    assert!(!c.answered(home), "the homing is already over");
    let off = off_all_first.then(|| c.send(Call::HeaterOffAll));
    let t0 = r.clock.now();
    let es = c.send(Call::Estop);
    let a = c.wait(Some(es), Duration::from_secs(120)).unwrap();
    assert!(a.result.is_some(), "{a:?}");
    let dt = r.clock.elapsed(t0).as_secs_f64();
    if let Some(off) = off {
        // Refused at intake (the homing runs), never waiting for it.
        let a = c.wait(Some(off), Duration::from_secs(1)).unwrap();
        assert_eq!(a.error.unwrap().code, ErrorCode::State);
    }
    dt
}

/// `heater.off_all` never parks the intake on the machine lock (review
/// finding 1 of ksk-rzgh): an emergency stop right behind it during a
/// homing is answered as fast as one alone.
#[test]
fn estop_behind_off_all_during_homing_is_prompt() {
    let alone = estop_delay_during_homing(41, false);
    let behind = estop_delay_during_homing(42, true);
    assert!(
        behind < alone + 0.5 && behind < 1.0,
        "estop behind heater.off_all: {behind} s, alone: {alone} s"
    );
}

/// The same with the all-off accepted and queued (lined up behind a
/// console heater target with the command thread held): the estop is
/// answered at once and cancels what waits.
#[test]
fn estop_behind_a_queued_off_all_is_prompt() {
    let (r, c) = Rig::up(47, &[]);
    c.call(Call::MachineEnable).unwrap();
    let h = r.daemon.as_ref().unwrap().handle();
    h.hold_commands(true);
    let st = c.send(Call::GcodeRun(GcodeRunParams {
        line: "M104 S200".into(),
    }));
    let off = c.send(Call::HeaterOffAll);
    r.sleep(50);
    assert!(!c.answered(off), "heater.off_all answered while queued");
    let t0 = r.clock.now();
    let es = c.send(Call::Estop);
    let a = c.wait(Some(es), Duration::from_secs(5)).unwrap();
    assert!(a.result.is_some(), "{a:?}");
    let dt = r.clock.elapsed(t0).as_secs_f64();
    assert!(dt < 0.5, "estop answered after {dt} s");
    for id in [st, off] {
        let a = c.wait(Some(id), Duration::from_secs(5)).unwrap();
        assert_eq!(a.error.unwrap().code, ErrorCode::Cancelled);
    }
    h.hold_commands(false);
    r.sleep(200);
    assert_eq!(target(&c, "hotend"), 0.0);
}

fn off_all_refusal(c: &LocalClient) -> ApiError {
    let e = c.call(Call::HeaterOffAll).unwrap_err();
    assert_eq!(e.code, ErrorCode::State, "{e:?}");
    assert!(
        e.message.contains("only while the printer is idle"),
        "{e:?}"
    );
    e
}

/// User decision 2026-12-07: during a homing `heater.off_all` is refused
/// at intake (not idle); the heaters keep their targets, the homing goes
/// on and ends normally.
#[test]
fn off_all_is_refused_during_a_homing() {
    let (r, c) = Rig::up(46, &[]);
    set_target(&c, "hotend", 200.0).unwrap();
    c.call(Call::MachineEnable).unwrap();
    let home = c.send(Call::MachineHome(HomeParams::default()));
    r.sleep(500);
    assert!(!c.answered(home), "the homing is already over");
    let e = off_all_refusal(&c);
    assert!(e.message.contains("`machine.home` is running"), "{e:?}");
    let h = c.wait(Some(home), Duration::from_secs(60)).unwrap();
    assert!(h.error.is_none(), "{h:?}");
    assert_eq!(target(&c, "hotend"), 200.0);
    // Idle again: taken.
    c.call(Call::HeaterOffAll).unwrap();
    assert_eq!(target(&c, "hotend"), 0.0);
}

/// Delta review finding 1 (ksk-rzgh): an all-off cannot leave a heater
/// calibration heating, because it is refused while one runs.
#[test]
fn off_all_is_refused_during_a_heater_calibration() {
    let (r, c) = Rig::up(48, &[]);
    let cal = c.send(Call::HeaterCalibrate(HeaterCalibrateParams {
        heater: "hotend".into(),
        target: 150.0,
        fan: None,
        method: kiseki_api::HeaterCalibrateMethod::Model,
    }));
    r.sleep(2000);
    assert!(!c.answered(cal), "the calibration is already over");
    let e = off_all_refusal(&c);
    assert!(e.message.contains("`heater.calibrate` is running"), "{e:?}");
    // machine.abort is the way to end it.
    c.call(Call::MachineAbort).unwrap();
    let a = c.wait(Some(cal), Duration::from_secs(10)).unwrap();
    assert!(a.error.is_some(), "{a:?}");
}

/// A command counts as ended once it is answered: an all-off sent while
/// the command thread has not yet cleared `running` is taken.
#[test]
fn off_all_right_after_an_answer_is_taken() {
    let (r, c) = Rig::up(50, &[]);
    let h = r.daemon.as_ref().unwrap().handle();
    h.hold_after_command(true);
    gcode(&c, "M104 S200").unwrap();
    let off = c.send(Call::HeaterOffAll);
    r.sleep(50);
    assert!(
        !c.answered(off),
        "refused: {:?}",
        c.wait(Some(off), Duration::ZERO)
    );
    h.hold_after_command(false);
    let a = c.wait(Some(off), Duration::from_secs(5)).unwrap();
    assert!(a.error.is_none(), "{a:?}");
    assert_eq!(target(&c, "hotend"), 0.0);
}

/// Request ids are the client's: another request with the running
/// command's id, answered at intake, does not end that command.
#[test]
fn reusing_the_running_id_does_not_end_the_command() {
    let (r, c) = Rig::up(51, &[]);
    c.call(Call::MachineEnable).unwrap();
    let home = c.send(Call::MachineHome(HomeParams::default()));
    r.sleep(500);
    c.handle().submit(c.id(), home, Call::StateGet);
    let a = c.wait(Some(home), Duration::from_secs(1)).unwrap();
    assert!(
        a.result.unwrap().get("summary").is_some(),
        "the homing is over"
    );
    let e = off_all_refusal(&c);
    assert!(e.message.contains("`machine.home` is running"), "{e:?}");
    let h = c.wait(Some(home), Duration::from_secs(60)).unwrap();
    assert!(h.error.is_none(), "{h:?}");
}

/// A `heater.off_all` behind a queued `job.start` is refused at intake:
/// from the `job.start` on the printer is printing (nothing else queues
/// behind it).
#[test]
fn off_all_behind_a_queued_job_start_is_refused() {
    let (r, c) = Rig::up(49, &[("wait.gcode", "G4 P100\n")]);
    c.call(Call::MachineEnable).unwrap();
    let h = r.daemon.as_ref().unwrap().handle();
    h.hold_commands(true);
    let job = c.send(Call::JobStart(JobStartParams {
        file: "wait.gcode".into(),
        run: None,
    }));
    r.sleep(50);
    let e = off_all_refusal(&c);
    assert_eq!(e.summary, Some(Summary::Printing), "{e:?}");
    h.hold_commands(false);
    let a = c.wait(Some(job), Duration::from_secs(30)).unwrap();
    assert!(a.error.is_none(), "{a:?}");
}

/// User decision 2026-12-07: a `heater.off_all` queued while idle runs in
/// order, after the console heater changes queued before it (so it wins
/// over them); a console target queued after it is taken.
#[test]
fn queued_off_all_runs_after_the_heater_changes_before_it() {
    let (r, c) = Rig::up(43, &[]);
    let h = r.daemon.as_ref().unwrap().handle();
    h.hold_commands(true);
    let st = c.send(Call::GcodeRun(GcodeRunParams {
        line: "M104 S200".into(),
    }));
    let m140 = c.send(Call::GcodeRun(GcodeRunParams {
        line: "M140 S60".into(),
    }));
    let off = c.send(Call::HeaterOffAll);
    let after = c.send(Call::GcodeRun(GcodeRunParams {
        line: "M140 S40".into(),
    }));
    r.sleep(50);
    h.hold_commands(false);
    for id in [st, m140, off, after] {
        let a = c.wait(Some(id), Duration::from_secs(30)).unwrap();
        assert!(a.error.is_none(), "{a:?}");
    }
    r.sleep(200);
    assert_eq!(target(&c, "hotend"), 0.0);
    assert_eq!(target(&c, "bed"), 40.0);
}

/// An action is not queued (K-683): a raise sent before a
/// `heater.off_all` was accepted and still waiting for the actions thread
/// is dropped (`cancelled`); one sent after it is applied at
/// once and turned off when the queued all-off runs (the stop came first
/// and runs last).
#[test]
fn actions_around_a_queued_off_all() {
    let (r, c) = Rig::up(53, &[]);
    let h = r.daemon.as_ref().unwrap().handle();
    h.hold_commands(true);
    h.hold_actions(true);
    let before = c.send(Call::HeaterSetTarget(HeaterSetTargetParams {
        heater: "hotend".into(),
        target: 200.0,
    }));
    let mut polls = 0;
    while !h.action_held() {
        polls += 1;
        assert!(polls < 100, "the action was not taken");
        r.sleep(10);
    }
    let off = c.send(Call::HeaterOffAll);
    r.sleep(50);
    h.hold_actions(false);
    let a = c.wait(Some(before), Duration::from_secs(5)).unwrap();
    assert_eq!(a.error.unwrap().code, ErrorCode::Cancelled);
    assert_eq!(target(&c, "hotend"), 0.0);
    set_target(&c, "bed", 40.0).unwrap();
    assert_eq!(target(&c, "bed"), 40.0);
    h.hold_commands(false);
    let a = c.wait(Some(off), Duration::from_secs(30)).unwrap();
    assert!(a.error.is_none(), "{a:?}");
    assert_eq!(target(&c, "bed"), 0.0);
}

/// With an eddy calibration session open (nothing running) an all-off is
/// refused at intake: no fault, the targets stay.
#[test]
fn off_all_is_refused_during_an_eddy_session() {
    let (_r, c) = Rig::up(52, &[]);
    set_target(&c, "hotend", 200.0).unwrap();
    c.call(Call::MachineEnable).unwrap();
    c.call(Call::MachineHome(HomeParams {
        axes: vec!["x".into(), "y".into()],
    }))
    .unwrap();
    c.call(Call::EddyStart).unwrap();
    let e = off_all_refusal(&c);
    assert!(e.message.contains("eddy calibration session"), "{e:?}");
    assert_ne!(c.state().unwrap().summary, Summary::Faulted);
    assert_eq!(target(&c, "hotend"), 200.0);
}

/// User decision 2026-12-07: an all-off accepted while idle that finds
/// the printer not idle when it runs (a command queued before it opened
/// an eddy calibration session) faults the machine; every heater ends
/// off.
#[test]
fn queued_off_all_finding_the_printer_busy_faults_the_machine() {
    let (r, c) = Rig::up(44, &[]);
    c.call(Call::MachineEnable).unwrap();
    c.call(Call::MachineHome(HomeParams {
        axes: vec!["x".into(), "y".into()],
    }))
    .unwrap();
    let h = r.daemon.as_ref().unwrap().handle();
    h.hold_commands(true);
    let st = c.send(Call::GcodeRun(GcodeRunParams {
        line: "M104 S200".into(),
    }));
    let eddy = c.send(Call::EddyStart);
    let off = c.send(Call::HeaterOffAll);
    r.sleep(50);
    assert!(!c.answered(off), "heater.off_all refused while idle");
    h.hold_commands(false);
    for id in [st, eddy] {
        let a = c.wait(Some(id), Duration::from_secs(30)).unwrap();
        assert!(a.error.is_none(), "{a:?}");
    }
    let a = c.wait(Some(off), Duration::from_secs(30)).unwrap();
    let e = a.error.unwrap();
    assert_eq!(e.code, ErrorCode::Fault, "{e:?}");
    assert!(e.message.contains("not idle"), "{e:?}");
    let d = wait(&c, 10, |d| d.summary == Summary::Faulted);
    assert!(d.heaters.iter().all(|h| h.target == 0.0), "{:?}", d.heaters);
    r.sleep(100);
    let on = heater_on_secs(&r);
    r.sleep(1000);
    assert_eq!(heater_on_secs(&r), on, "a heater is still driven");
}
