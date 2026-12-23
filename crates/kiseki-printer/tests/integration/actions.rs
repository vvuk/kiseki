// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Output actions (`fan.set`, `heater.set_target`) on the `daemon-actions`
//! thread, apart from every G-code stream (K-683;
//! `docs/dev/09-host.md`, "Typed methods for the panels"), on the simulated
//! Ender 3 config in virtual time.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_api::{
    ApiError, BatchResult, Call, ErrorCode, FactorsParams, FactorsState, FanSetParams,
    GcodeBatchParams, GcodeOffsetParams, GcodeRunParams, HeaterCalibrateParams,
    HeaterSetTargetParams, HomeParams, JobStartParams, Notification, StateDoc, Summary, Topic,
    TopicsParams,
};
use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_gcode::testprint::{Heat, TestPrint, generate};
use kiseki_machine::sim::SimOptions;
use kiseki_printer::{Daemon, DaemonHandle, DaemonOptions, LocalClient};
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
    dir: PathBuf,
}

impl Rig {
    fn up(seed: u64, files: &[(&str, &str)]) -> (Rig, LocalClient) {
        let dir = std::env::temp_dir().join(format!(
            "kiseki-printer-actions-{}-{}",
            std::process::id(),
            DIRS.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (name, text) in files {
            std::fs::write(dir.join(name), text).unwrap();
        }
        let clock = kiseki_time::World::new(seed);
        let (source, _sim) = kiseki_printer::sim_source(SimOptions {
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
            dir,
        };
        let c = r.handle().client();
        let d = wait(&c, 30, |d| d.summary != Summary::Connecting);
        assert_eq!(d.summary, Summary::Idle, "{d:?}");
        (r, c)
    }

    fn handle(&self) -> DaemonHandle {
        self.daemon.as_ref().unwrap().handle()
    }

    fn sleep(&self, ms: u64) {
        self.clock.sleep(Duration::from_millis(ms));
    }

    /// Hold the next action between intake and set; wait until it is held.
    fn held(&self) {
        let h = self.handle();
        let mut polls = 0;
        while !h.action_held() {
            polls += 1;
            assert!(polls < 200, "the actions thread took nothing");
            self.sleep(10);
        }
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

fn heater(name: &str, target: f64) -> Call {
    Call::HeaterSetTarget(HeaterSetTargetParams {
        heater: name.into(),
        target,
    })
}

fn fan(name: &str, duty: f64) -> Call {
    Call::FanSet(FanSetParams {
        fan: name.into(),
        duty,
    })
}

fn gcode(c: &LocalClient, line: &str) -> Result<serde_json::Value, ApiError> {
    c.call_within(
        Call::GcodeRun(GcodeRunParams { line: line.into() }),
        Duration::from_secs(120),
    )
}

fn send_gcode(c: &LocalClient, line: &str) -> u64 {
    c.send(Call::GcodeRun(GcodeRunParams { line: line.into() }))
}

fn batch(c: &LocalClient, lines: &[&str]) -> u64 {
    c.send(Call::GcodeBatch(GcodeBatchParams {
        lines: lines.iter().map(|l| (*l).to_string()).collect(),
        stats: false,
    }))
}

fn answer(c: &LocalClient, id: u64, secs: u64) -> Result<serde_json::Value, ApiError> {
    c.wait(Some(id), Duration::from_secs(secs))
        .unwrap_or_else(|| panic!("request {id} not answered within {secs} s"))
        .into_result()
}

fn target(c: &LocalClient, name: &str) -> f64 {
    c.state()
        .unwrap()
        .heaters
        .iter()
        .find(|h| h.name == name)
        .unwrap()
        .target
}

fn temp(c: &LocalClient, name: &str) -> f64 {
    c.state()
        .unwrap()
        .heaters
        .iter()
        .find(|h| h.name == name)
        .unwrap()
        .temp
        .unwrap()
}

fn fan_duty(c: &LocalClient, name: &str) -> f64 {
    c.state()
        .unwrap()
        .fans
        .iter()
        .find(|f| f.name == name)
        .unwrap()
        .set_duty
}

/// An action answered within `ms` of virtual time.
fn prompt(r: &Rig, c: &LocalClient, call: Call, ms: u64) -> Result<serde_json::Value, ApiError> {
    let t0 = r.clock.now();
    let id = c.send(call);
    let a = c.wait(Some(id), Duration::from_millis(ms));
    let took = r.clock.elapsed(t0);
    a.unwrap_or_else(|| panic!("not answered within {ms} ms ({took:?})"))
        .into_result()
}

fn factors_set(speed: Option<f64>, flow: Option<f64>) -> Call {
    Call::FactorsSet(FactorsParams { speed, flow })
}

/// The `factors` object: (speed, flow), percent.
fn factors(c: &LocalClient) -> (f64, f64) {
    let r: kiseki_api::objects::ObjectsGetResult = serde_json::from_value(
        c.call(Call::ObjectsGet(kiseki_api::objects::ObjectsGetParams {
            select: [("factors".to_string(), None)].into(),
        }))
        .unwrap(),
    )
    .unwrap();
    let f: FactorsState = serde_json::from_value(r.objects["factors"].clone()).unwrap();
    (f.speed, f.flow)
}

fn home(c: &LocalClient) {
    c.call(Call::MachineEnable).unwrap();
    c.call_within(
        Call::MachineHome(HomeParams::default()),
        Duration::from_secs(120),
    )
    .unwrap();
}

/// A G-code stream keeps its order: a batch `M109` then `SET_FAN_SPEED` sets
/// the fan only after the wait; a `gcode.run M106` sent during the wait
/// runs after the batch.
#[test]
fn stream_order_is_kept_around_a_wait() {
    let (r, c) = Rig::up(71, &[]);
    let b = batch(&c, &["M109 S60", "SET_FAN_SPEED FAN=part SPEED=1"]);
    r.sleep(1000);
    let m106 = send_gcode(&c, "M106 S128");
    r.sleep(500);
    assert!(!c.answered(b), "the wait is over already");
    assert_eq!(fan_duty(&c, "part"), 0.0);
    assert!(!c.answered(m106), "M106 ran before the batch");
    let v: BatchResult = serde_json::from_value(answer(&c, b, 300).unwrap()).unwrap();
    assert!(v.failed.is_none(), "{v:?}");
    answer(&c, m106, 30).unwrap();
    assert!((fan_duty(&c, "part") - 128.0 / 255.0).abs() < 0.01);
}

/// `fan.set` during a console `M109`: applied and answered within
/// 250 ms, the batch still waiting; a heater raise lengthens the wait, and
/// the bed to 0 during `M190` fails the line, no fault.
#[test]
fn actions_during_a_console_heat_wait() {
    let (r, c) = Rig::up(72, &[]);
    let b = batch(&c, &["M109 S60", "M190 S40"]);
    r.sleep(1000);
    prompt(&r, &c, fan("part", 0.5), 250).unwrap();
    assert!((fan_duty(&c, "part") - 0.5).abs() < 0.01);
    assert!(!c.answered(b), "the batch ended");
    // A raise of the waited-for heater: the wait follows it.
    prompt(&r, &c, heater("hotend", 80.0), 250).unwrap();
    assert_eq!(target(&c, "hotend"), 80.0);
    // The hotend reaches 80 before the batch goes on to the bed.
    wait(&c, 300, |d| {
        d.heaters
            .iter()
            .any(|h| h.name == "bed" && h.target == 40.0)
    });
    assert!(temp(&c, "hotend") > 75.0, "{}", temp(&c, "hotend"));
    // The bed to 0 during its M190 ends the line; no fault.
    r.sleep(500);
    prompt(&r, &c, heater("bed", 0.0), 250).unwrap();
    let v: BatchResult = serde_json::from_value(answer(&c, b, 30).unwrap()).unwrap();
    let f = v.failed.expect("M190 failed");
    assert_eq!(f.line, 2, "{f:?}");
    assert!(f.error.message.contains("no target"), "{f:?}");
    assert_eq!(c.state().unwrap().summary, Summary::Idle);
}

/// `fan.set` during the motion drain of a console move: at once.
#[test]
fn fan_set_acts_during_a_consoles_motion() {
    let (r, c) = Rig::up(73, &[]);
    home(&c);
    gcode(&c, "G1 X20 Y20 F6000").unwrap();
    let mv = send_gcode(&c, "G1 X200 Y200 F600");
    r.sleep(1000);
    prompt(&r, &c, fan("part", 0.75), 250).unwrap();
    assert!((fan_duty(&c, "part") - 0.75).abs() < 0.01);
    assert!(!c.answered(mv), "the move ended");
    answer(&c, mv, 60).unwrap();
}

/// The extrusion-minimum crossing rule: refused only from at
/// or above 170 °C to below while a command runs or a job prints; never
/// idle or paused. A console `M104 S100` during a print keeps the
/// runner's own rule.
#[test]
fn extrusion_minimum_crossing() {
    let program = generate(&TestPrint {
        layers: 3,
        centre: [110.0, 110.0],
        radius: 20.0,
        chord: 0.4,
        heat: Some(Heat {
            bed: 40.0,
            hotend: 175.0,
        }),
    });
    let (r, c) = Rig::up(74, &[("ring.gcode", &program)]);
    c.call(heater("hotend", 150.0)).unwrap();
    // A command runs (a bed heat wait).
    let d = send_gcode(&c, "M190 S80");
    r.sleep(500);
    assert!(!c.answered(d), "the heat wait ended");
    c.call(heater("hotend", 100.0)).unwrap();
    c.call(heater("hotend", 210.0)).unwrap();
    c.call(heater("hotend", 180.0)).unwrap();
    let e = c.call(heater("hotend", 150.0)).unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e:?}");
    assert!(e.message.contains("extrusion minimum"), "{e:?}");
    assert!(
        e.message
            .ends_with("while `gcode.run` runs; machine.abort ends it"),
        "{e:?}"
    );
    assert_eq!(target(&c, "hotend"), 180.0);
    c.call(Call::MachineAbort).unwrap();
    let _ = answer(&c, d, 10);
    // Idle: anything.
    c.call(heater("hotend", 0.0)).unwrap();
    // Printing.
    home(&c);
    c.call(Call::JobStart(JobStartParams {
        file: "ring.gcode".into(),
        run: None,
    }))
    .unwrap();
    wait(&c, 600, |d| {
        d.job
            .as_ref()
            .is_some_and(|j| j.waiting.is_none() && j.line > 20)
    });
    let e = c.call(heater("hotend", 150.0)).unwrap_err();
    assert!(e.message.contains("extrusion minimum"), "{e:?}");
    // The way out during a job: machine.abort is refused while printing.
    assert!(
        e.message
            .ends_with("while the job prints; job.pause or job.cancel first"),
        "{e:?}"
    );
    assert!(
        c.call(Call::MachineAbort)
            .unwrap_err()
            .message
            .contains("not while printing")
    );
    // The console line keeps the runner's rule.
    let e = gcode(&c, "M104 S100").unwrap_err();
    assert!(e.message.contains("extrusion minimum"), "{e:?}");
    assert_eq!(target(&c, "hotend"), 175.0);
    // Paused: anything.
    c.call(Call::JobPause).unwrap();
    wait(&c, 60, |d| d.summary == Summary::Paused);
    c.call(heater("hotend", 0.0)).unwrap();
    assert_eq!(target(&c, "hotend"), 0.0);
    c.call(Call::JobCancel).unwrap();
    wait(&c, 60, |d| d.summary == Summary::Idle);
}

/// Actions while a job prints and while it is paused: answered within
/// 250 ms; the job goes on to its end.
#[test]
fn actions_during_a_job() {
    let program = generate(&TestPrint {
        layers: 2,
        centre: [110.0, 110.0],
        radius: 15.0,
        chord: 0.4,
        heat: Some(Heat {
            bed: 40.0,
            hotend: 175.0,
        }),
    });
    let (r, c) = Rig::up(75, &[("ring.gcode", &program)]);
    home(&c);
    c.call(Call::JobStart(JobStartParams {
        file: "ring.gcode".into(),
        run: None,
    }))
    .unwrap();
    wait(&c, 600, |d| {
        d.job
            .as_ref()
            .is_some_and(|j| j.waiting.is_none() && j.line > 20)
    });
    prompt(&r, &c, fan("part", 0.4), 250).unwrap();
    prompt(&r, &c, heater("bed", 45.0), 250).unwrap();
    assert_eq!(target(&c, "bed"), 45.0);
    c.call(Call::JobPause).unwrap();
    wait(&c, 60, |d| d.summary == Summary::Paused);
    prompt(&r, &c, fan("part", 0.6), 250).unwrap();
    prompt(&r, &c, heater("hotend", 180.0), 250).unwrap();
    c.call(Call::JobResume).unwrap();
    let d = wait(&c, 900, |d| d.summary == Summary::Idle);
    let j = d.last_job.expect("a last job");
    assert_eq!(j.status.state, "done", "{j:?}");
}

/// The file is the print's plan: a target the file queued before an
/// action still lands at its print time.
#[test]
fn file_targets_queued_before_an_action_still_apply() {
    // The job's end turns the heaters off: the dwell keeps it printing
    // while the file's target is looked at.
    let file = "G90\nG1 X200 F600\nM104 S60\nG4 P20000\n";
    let (r, c) = Rig::up(76, &[("t.gcode", file)]);
    home(&c);
    gcode(&c, "G1 X20 Y20 F6000").unwrap();
    c.call(Call::JobStart(JobStartParams {
        file: "t.gcode".into(),
        run: None,
    }))
    .unwrap();
    r.sleep(2000);
    c.call(heater("hotend", 70.0)).unwrap();
    assert_eq!(target(&c, "hotend"), 70.0);
    let d = wait(&c, 120, |d| {
        d.heaters
            .iter()
            .any(|h| h.name == "hotend" && h.target != 70.0)
    });
    assert_eq!(d.summary, Summary::Printing);
    assert_eq!(target(&c, "hotend"), 60.0);
    c.call(Call::JobCancel).unwrap();
}

/// Every action makes one `console` entry, applied or refused; an applied
/// change one `info` event (also `gcode_offset.*`).
#[test]
fn actions_make_console_lines_and_events() {
    let (_r, c) = Rig::up(77, &[]);
    c.call(Call::Subscribe(TopicsParams {
        topics: vec![Topic::Console, Topic::Event],
    }))
    .unwrap();
    let _ = c.take_notifications();
    c.call(fan("part", 0.5)).unwrap();
    c.call(fan("part", 0.5)).unwrap(); // no change: no event
    c.call(heater("hotend", 50.0)).unwrap();
    c.call(fan("nope", 0.5)).unwrap_err();
    c.call(Call::GcodeOffsetAdjust(GcodeOffsetParams {
        z: Some(0.02),
        ..GcodeOffsetParams::default()
    }))
    .unwrap();
    c.call(factors_set(Some(90.0), None)).unwrap();
    c.call(factors_set(Some(90.0), None)).unwrap(); // no change: no event
    let e = c.call(factors_set(None, Some(0.5))).unwrap_err();
    assert_eq!(e.code, ErrorCode::BadRequest, "{e:?}");
    let e = c.call(factors_set(None, None)).unwrap_err();
    assert_eq!(e.code, ErrorCode::BadRequest, "{e:?}");
    let notes = c.take_notifications();
    let lines: Vec<(String, bool)> = notes
        .iter()
        .filter_map(|n| match n {
            Notification::Console(e) => Some((e.line.clone(), e.error.is_some())),
            _ => None,
        })
        .collect();
    assert_eq!(
        lines,
        vec![
            ("fan.set part 0.50".to_string(), false),
            ("fan.set part 0.50".to_string(), false),
            ("heater.set_target hotend 50".to_string(), false),
            ("fan.set nope 0.50".to_string(), true),
            ("gcode_offset.adjust z=+0.02".to_string(), false),
            ("factors.set speed=90".to_string(), false),
            ("factors.set speed=90".to_string(), false),
            ("factors.set flow=0.5".to_string(), true),
            ("factors.set".to_string(), true),
        ]
    );
    let events: Vec<String> = notes
        .iter()
        .filter_map(|n| match n {
            Notification::Event(e) if e.message.contains(" by client ") => Some(e.message.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(events.len(), 4, "{events:?}");
    assert!(events[0].starts_with("fan.set by client"), "{events:?}");
    assert!(events[0].ends_with("part 50 %"), "{events:?}");
    assert!(events[1].ends_with("hotend 50 °C"), "{events:?}");
    assert!(events[2].starts_with("gcode_offset.adjust"), "{events:?}");
    assert!(events[3].starts_with("factors.set by client"), "{events:?}");
    assert!(events[3].ends_with("speed 90 %, flow 100 %"), "{events:?}");
}

/// K-705 for actions: during a homing (the machine lock held for its
/// whole length) `fan.set` waits, `gcode_offset.adjust`, `factors.set`
/// and `estop` are answered at once; the waiting action is dropped by the stop.
#[test]
fn intake_stays_free_during_a_homing() {
    let (r, c) = Rig::up(78, &[]);
    c.call(Call::MachineEnable).unwrap();
    let homing = c.send(Call::MachineHome(HomeParams::default()));
    wait(&c, 30, |d| d.machine_age_s > 0.3);
    let f = c.send(fan("part", 0.5));
    r.sleep(100);
    assert!(!c.answered(f), "the fan waits for the homing");
    prompt(
        &r,
        &c,
        Call::GcodeOffsetAdjust(GcodeOffsetParams {
            z: Some(-0.1),
            ..GcodeOffsetParams::default()
        }),
        200,
    )
    .unwrap();
    let v = prompt(&r, &c, factors_set(Some(80.0), None), 200).unwrap();
    assert_eq!(v["speed"], 80.0);
    assert!(!c.answered(homing), "the homing ended");
    let t0 = r.clock.now();
    c.call(Call::Estop).unwrap();
    assert!(r.clock.elapsed(t0) < Duration::from_secs(1));
    assert!(answer(&c, homing, 5).is_err());
    let e = answer(&c, f, 5).unwrap_err();
    assert_eq!(e.code, ErrorCode::Cancelled, "{e:?}");
    assert_eq!(fan_duty(&c, "part"), 0.0);
}

/// Outputs wait for a whole homing: answered only when it
/// ends, then applied.
#[test]
fn outputs_wait_for_a_whole_homing() {
    let (r, c) = Rig::up(79, &[]);
    c.call(Call::MachineEnable).unwrap();
    let homing = c.send(Call::MachineHome(HomeParams::default()));
    wait(&c, 30, |d| d.machine_age_s > 0.3);
    let f = c.send(fan("part", 0.5));
    let mut polls = 0;
    while !c.answered(homing) {
        assert!(!c.answered(f), "the fan answered during the homing");
        polls += 1;
        assert!(polls < 1200, "the homing did not end");
        r.sleep(100);
    }
    answer(&c, homing, 1).unwrap();
    answer(&c, f, 5).unwrap();
    assert!((fan_duty(&c, "part") - 0.5).abs() < 0.01);
}

/// A raise taken before an accepted `machine.abort` is dropped
/// (`cancelled`, heaters stay 0); an abort answered `nothing` drops
/// nothing.
#[test]
fn raise_overtaken_by_abort_is_dropped() {
    let (r, c) = Rig::up(80, &[]);
    let h = r.handle();
    let b = batch(&c, &["M109 S60"]);
    r.sleep(500);
    h.hold_actions(true);
    let raise = c.send(heater("bed", 50.0));
    r.held();
    c.call(Call::MachineAbort).unwrap();
    let _ = answer(&c, b, 10);
    h.hold_actions(false);
    let e = answer(&c, raise, 5).unwrap_err();
    assert_eq!(e.code, ErrorCode::Cancelled, "{e:?}");
    assert!(e.message.contains("machine.abort"), "{e:?}");
    r.sleep(200);
    assert_eq!(target(&c, "bed"), 0.0);
    assert_eq!(target(&c, "hotend"), 0.0);
    // Idle: the abort ends nothing and drops nothing.
    h.hold_actions(true);
    let raise = c.send(heater("bed", 50.0));
    r.held();
    c.call(Call::MachineAbort).unwrap();
    h.hold_actions(false);
    answer(&c, raise, 5).unwrap();
    assert_eq!(target(&c, "bed"), 50.0);
    // A lowering is never dropped by a stop epoch.
    let d = send_gcode(&c, "G4 S600");
    r.sleep(100);
    h.hold_actions(true);
    let lower = c.send(heater("bed", 20.0));
    r.held();
    c.call(Call::MachineAbort).unwrap();
    let _ = answer(&c, d, 10);
    h.hold_actions(false);
    answer(&c, lower, 5).unwrap();
    assert_eq!(target(&c, "bed"), 20.0);
}

/// An action held across `estop` and `machine.recover`: dropped by its
/// `estop_seq`; fan and heater untouched.
#[test]
fn in_flight_action_across_estop_and_recover() {
    let (r, c) = Rig::up(81, &[]);
    let h = r.handle();
    h.hold_actions(true);
    let f = c.send(fan("part", 0.5));
    r.held();
    let t = c.send(heater("hotend", 50.0));
    r.sleep(50);
    c.call(Call::Estop).unwrap();
    // The one still in the inbox: answered by the estop.
    let e = answer(&c, t, 1).unwrap_err();
    assert_eq!(e.code, ErrorCode::Cancelled, "{e:?}");
    c.call(Call::MachineRecover).unwrap();
    h.hold_actions(false);
    let e = answer(&c, f, 5).unwrap_err();
    assert_eq!(e.code, ErrorCode::Cancelled, "{e:?}");
    assert!(e.message.contains("emergency stop"), "{e:?}");
    assert_eq!(fan_duty(&c, "part"), 0.0);
    assert_eq!(target(&c, "hotend"), 0.0);
}

/// An action on the heater (and the fan) a `heater.calibrate` started
/// after the action was taken: refused by the machine's guard.
#[test]
fn action_racing_heater_calibrate() {
    let (r, c) = Rig::up(82, &[]);
    let h = r.handle();
    h.hold_actions(true);
    let t = c.send(heater("hotend", 200.0));
    r.held();
    let f = c.send(fan("part", 0.3));
    let cal = c.send(Call::HeaterCalibrate(HeaterCalibrateParams {
        heater: "hotend".into(),
        target: 150.0,
        fan: Some("part".into()),
        method: kiseki_api::HeaterCalibrateMethod::Model,
    }));
    r.sleep(1000);
    assert!(!c.answered(cal), "the calibration ended");
    h.hold_actions(false);
    for id in [t, f] {
        let e = answer(&c, id, 5).unwrap_err();
        assert_eq!(e.code, ErrorCode::Refused, "{e:?}");
        assert!(e.message.contains("heater.calibrate"), "{e:?}");
    }
    assert_eq!(target(&c, "hotend"), 0.0);
    // Other outputs run.
    c.call(heater("bed", 30.0)).unwrap();
    c.call(Call::MachineAbort).unwrap();
    assert!(answer(&c, cal, 10).is_err());
    // After the run: free again.
    c.call(heater("hotend", 50.0)).unwrap();
    c.call(fan("part", 0.3)).unwrap();
}

/// Refusals by state at intake: latched `state`, faulted `fault`; an eddy
/// calibration session does not stop them.
#[test]
fn actions_refused_by_state() {
    let (r, c) = Rig::up(83, &[]);
    home(&c);
    c.call(Call::EddyStart).unwrap();
    c.call(fan("part", 0.5)).unwrap();
    c.call(Call::EddyAbort).unwrap();
    // Faulted (a halt of the machine, no daemon latch).
    r.handle().machine().unwrap().halt("test fault");
    wait(&c, 10, |d| d.summary == Summary::Faulted);
    let e = c.call(fan("part", 0.2)).unwrap_err();
    assert_eq!(e.code, ErrorCode::Fault, "{e:?}");
    c.call(Call::MachineRecover).unwrap();
    wait(&c, 10, |d| d.summary == Summary::Idle);
    c.call(Call::Estop).unwrap();
    let e = c.call(heater("bed", 30.0)).unwrap_err();
    assert_eq!(e.code, ErrorCode::State, "{e:?}");
    assert!(e.message.contains("machine.recover"), "{e:?}");
    // The cell actions still apply.
    c.call(Call::GcodeOffsetAdjust(GcodeOffsetParams {
        z: Some(0.01),
        ..GcodeOffsetParams::default()
    }))
    .unwrap();
    c.call(factors_set(None, Some(95.0))).unwrap();
    assert_eq!(factors(&c), (100.0, 95.0));
}

/// 16 actions may wait (the one being applied included); the 17th is
/// `busy`.
#[test]
fn actions_inbox_full_is_busy() {
    let (r, c) = Rig::up(84, &[]);
    let h = r.handle();
    h.hold_actions(true);
    let first = c.send(fan("part", 0.1));
    r.held();
    let ids: Vec<u64> = (0..15)
        .map(|i| c.send(fan("part", f64::from(i) / 20.0)))
        .collect();
    let over = c.send(fan("part", 0.9));
    let e = answer(&c, over, 1).unwrap_err();
    assert_eq!(e.code, ErrorCode::Busy, "{e:?}");
    h.hold_actions(false);
    answer(&c, first, 5).unwrap();
    for id in ids {
        answer(&c, id, 5).unwrap();
    }
    assert!((fan_duty(&c, "part") - 0.7).abs() < 0.01);
}

/// Shutdown with an action waiting behind a homing: answered once, not
/// applied, the thread joined.
#[test]
fn shutdown_with_an_action_waiting_for_the_lock() {
    let (mut r, c) = Rig::up(85, &[]);
    c.call(Call::MachineEnable).unwrap();
    let _homing = c.send(Call::MachineHome(HomeParams::default()));
    wait(&c, 30, |d| d.machine_age_s > 0.3);
    let t = c.send(heater("hotend", 200.0));
    r.sleep(100);
    assert!(!c.answered(t));
    r.daemon.take().unwrap().shutdown();
    let e = c
        .wait(Some(t), Duration::from_secs(1))
        .expect("answered")
        .into_result()
        .unwrap_err();
    assert!(
        matches!(e.code, ErrorCode::Cancelled | ErrorCode::State),
        "{e:?}"
    );
    assert!(!c.answered(t), "answered twice");
}

/// Shutdown with a raise held during a console `G4` (its abort leaves
/// the machine Ready, no fault): dropped by the shutdown itself, never
/// set before the machine's heaters-off.
#[test]
fn shutdown_drops_a_held_raise_with_no_fault_on_the_way() {
    let (mut r, c) = Rig::up(86, &[]);
    let h = r.handle();
    let d = send_gcode(&c, "G4 S600");
    r.sleep(100);
    h.hold_actions(true);
    let t = c.send(heater("hotend", 200.0));
    r.held();
    // Released by the shutdown's stop of the actions thread.
    r.daemon.take().unwrap().shutdown();
    let e = c
        .wait(Some(t), Duration::from_secs(1))
        .expect("answered")
        .into_result()
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Cancelled, "{e:?}");
    assert!(e.message.contains("shutting down"), "{e:?}");
    assert!(!c.answered(t), "answered twice");
    let _ = c.wait(Some(d), Duration::from_secs(1));
}

/// Start `ring.gcode` ([`ring`]) and wait until it prints past its heat
/// waits.
fn ring_job(c: &LocalClient) {
    home(c);
    c.call(Call::JobStart(JobStartParams {
        file: "ring.gcode".into(),
        run: None,
    }))
    .unwrap();
    wait(c, 600, |d| {
        d.job
            .as_ref()
            .is_some_and(|j| j.waiting.is_none() && j.line > 20)
    });
}

/// A ring print on the fixture, heating bed 40 and hotend 175.
fn ring(layers: u32) -> String {
    generate(&TestPrint {
        layers,
        centre: [110.0, 110.0],
        radius: 20.0,
        chord: 0.4,
        heat: Some(Heat {
            bed: 40.0,
            hotend: 175.0,
        }),
    })
}

/// A raise held across an accepted `job.cancel` is dropped
/// (`cancelled`); the cancel's heaters-off stands.
#[test]
fn raise_overtaken_by_job_cancel_is_dropped() {
    let p = ring(3);
    let (r, c) = Rig::up(87, &[("ring.gcode", &p)]);
    ring_job(&c);
    let h = r.handle();
    h.hold_actions(true);
    let raise = c.send(heater("bed", 60.0));
    r.held();
    c.call(Call::JobCancel).unwrap();
    wait(&c, 60, |d| d.summary == Summary::Idle);
    h.hold_actions(false);
    let e = answer(&c, raise, 5).unwrap_err();
    assert_eq!(e.code, ErrorCode::Cancelled, "{e:?}");
    assert!(e.message.contains("job.cancel"), "{e:?}");
    r.sleep(200);
    assert_eq!(target(&c, "bed"), 0.0);
}

/// A raise taken before a machine fault and held across `machine.recover`
/// is dropped: it never lands on the recovered machine.
#[test]
fn raise_across_fault_and_recover_is_dropped() {
    let (r, c) = Rig::up(88, &[]);
    let h = r.handle();
    h.hold_actions(true);
    let raise = c.send(heater("hotend", 200.0));
    r.held();
    h.machine().unwrap().halt("test fault");
    wait(&c, 10, |d| d.summary == Summary::Faulted);
    c.call(Call::MachineRecover).unwrap();
    wait(&c, 10, |d| d.summary == Summary::Idle);
    h.hold_actions(false);
    let e = answer(&c, raise, 5).unwrap_err();
    assert_eq!(e.code, ErrorCode::Cancelled, "{e:?}");
    assert!(e.message.contains("machine.recover"), "{e:?}");
    r.sleep(200);
    assert_eq!(target(&c, "hotend"), 0.0);
    // A new request after the recover applies.
    c.call(heater("hotend", 50.0)).unwrap();
    assert_eq!(target(&c, "hotend"), 50.0);
}

/// `factors.set` during a console batch of long moves: answered at once,
/// the batch still running; the moves planned after it run at the new
/// speed (the batch ends far sooner than at 100 %), and an `M220` the
/// batch reads later overrides it (K-685).
#[test]
fn factors_set_during_a_console_batch_applies_to_later_moves() {
    let (r, c) = Rig::up(85, &[]);
    home(&c);
    gcode(&c, "G1 X20 Y20 F6000").unwrap();
    // 20 moves of 36 mm at 10 mm/s: 3.6 s each, 72 s at 100 %; then
    // M220 S100 and two more moves.
    let mut lines: Vec<&str> = ["G1 X56 F600", "G1 X20 F600"].repeat(10);
    lines.extend(["M220 S100", "G1 X56 F600", "G1 X20 F600"]);
    let t0 = r.clock.now();
    let b = batch(&c, &lines);
    r.sleep(5000);
    let v = prompt(&r, &c, factors_set(Some(200.0), None), 250).unwrap();
    assert_eq!(v["speed"], 200.0);
    assert_eq!(factors(&c), (200.0, 100.0));
    assert!(!c.answered(b), "the batch ended");
    let v: BatchResult = serde_json::from_value(answer(&c, b, 300).unwrap()).unwrap();
    assert!(v.failed.is_none(), "{v:?}");
    let took = r.clock.elapsed(t0);
    // At 100 % throughout: 79 s. The moves already queued when the factor
    // changed (the window takes at least two moves, plus the pending and
    // committed ones: about 7 here) keep 10 mm/s, the rest of the 20 run
    // at 20 mm/s, the last two at 10 again: 56 s. Every one of the 20 at
    // 20 mm/s would be 43 s.
    assert!(took < Duration::from_secs(70), "{took:?}");
    assert!(took > Duration::from_secs(43), "{took:?}");
    assert_eq!(factors(&c), (100.0, 100.0));
}

/// The factors and the job: a console setting does not reach a job (100 %
/// at its start), `factors.set` and an injected console `M221` act while
/// it prints, and its end puts both back to 100 % (K-685).
#[test]
fn factors_during_a_job_and_their_lifetime() {
    // 30 s of 3.6 s moves before the file's own M220 is read.
    let file = format!(
        "G90\nG1 X20 Y20 F6000\n{}M220 S50\nG1 X56 F600\n",
        "G1 X56 F600\nG1 X20 F600\n".repeat(5)
    );
    let (r, c) = Rig::up(86, &[("f.gcode", &file)]);
    home(&c);
    let v: FactorsState =
        serde_json::from_value(c.call(factors_set(Some(80.0), Some(90.0))).unwrap()).unwrap();
    assert_eq!((v.speed, v.flow), (80.0, 90.0));
    c.call(Call::JobStart(JobStartParams {
        file: "f.gcode".into(),
        run: None,
    }))
    .unwrap();
    wait(&c, 60, |d| d.summary == Summary::Printing);
    assert_eq!(factors(&c), (100.0, 100.0));
    r.sleep(3000);
    prompt(&r, &c, factors_set(None, Some(110.0)), 250).unwrap();
    assert_eq!(factors(&c), (100.0, 110.0));
    // A console line given to the job writes the same cell.
    gcode(&c, "M221 S95").unwrap();
    let mut polls = 0;
    while factors(&c) != (100.0, 95.0) {
        polls += 1;
        assert!(polls < 50, "{:?}", factors(&c));
        r.sleep(100);
    }
    let d = wait(&c, 600, |d| d.summary == Summary::Idle);
    assert_eq!(d.last_job.expect("a last job").status.state, "done");
    assert_eq!(factors(&c), (100.0, 100.0));
}
