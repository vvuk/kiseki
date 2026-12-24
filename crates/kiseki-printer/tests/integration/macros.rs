// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Extended G-code macros under the daemon on the simulated Ender 3, in
//! virtual time: the shipped `PA_TOWER` as the job (`job.start {run}`)
//! with its progress, a macro from the console, `machine.abort` reaching a
//! console macro between its lines, and `job.start {run}` refusals; the
//! builtin heater commands (`SET_HEATER_TEMPERATURE`, `TEMPERATURE_WAIT`,
//! `TURN_OFF_HEATERS`) on the chamber fixture: idle console, job,
//! injection, pause, cancel, `machine.abort`, a fault, `session.reconnect`
//! and a daemon shutdown during a wait.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_api::{
    ApiError, Call, ErrorCode, GcodeRunParams, JobStartParams, Notification, OutputResult,
    StateDoc, Summary, Topic, TopicsParams,
};
use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_machine::sim::SimOptions;
use kiseki_printer::{Daemon, DaemonOptions, LocalClient, SimSlot};
use kiseki_time::Clock;
use std::path::{Path, PathBuf};
use std::time::Duration;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The test fixture Ender with the macros of `ender3-skr-mini-eddy.kdl`
/// (the shipped tower) and a test loop.
fn config(tag: &str) -> PrinterConfig {
    let dir = std::env::temp_dir().join(format!(
        "kiseki-printer-macros-{tag}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("top.kdl"),
        r#"format-version 1
include "ender3-skr-mini-test-fixture.kdl"
gcode-macro "SAY" {
    param "T" type="string" required=#true description="What to say"
    gcode "ECHO {T}"
}
gcode-macro "SPIN" visible=#false group="test" {
    gcode """
        LET i=0
        WHILE {i < 5000}
          G4 P100
          LET i={i + 1}
        END
        """
}
gcode-macro "GUARD" visible=#false group="test" {
    param "STOP" type="number" default=0
    gcode """
        IF {STOP > 0}
          M112
        END
        ECHO went on
        """
}
"#,
    )
    .unwrap();
    let mut cfg = PrinterConfig::load(
        dir.join("top.kdl"),
        &LoadOptions {
            board_dirs: vec![root().join("configs/boards")],
            include_dirs: vec![root().join("configs/printers")],
            ..Default::default()
        },
    )
    .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    let eddy = PrinterConfig::load(
        root().join("configs/printers/ender3-skr-mini-eddy.kdl"),
        &LoadOptions::default(),
    )
    .unwrap();
    cfg.macros.list.extend(eddy.macros.list.iter().cloned());
    kiseki_machine::sim::with_model_calibration(cfg)
}

struct Rig {
    clock: Clock,
    daemon: Option<Daemon>,
    sim: SimSlot,
    dir: PathBuf,
}

impl Rig {
    fn up(seed: u64, tag: &str) -> (Rig, LocalClient) {
        Rig::with(seed, tag, config(tag), &[])
    }

    /// A daemon on `cfg` with `files` in its G-code directory, idle.
    fn with(
        seed: u64,
        tag: &str,
        cfg: PrinterConfig,
        files: &[(&str, &str)],
    ) -> (Rig, LocalClient) {
        let dir = std::env::temp_dir().join(format!(
            "kiseki-printer-macros-gc-{tag}-{}",
            std::process::id()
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
        let mut opts = DaemonOptions::new("ender3-macros", Ok(cfg), source, &dir);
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
}

impl Drop for Rig {
    fn drop(&mut self) {
        if let Some(d) = self.daemon.take() {
            if std::thread::panicking() {
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| d.shutdown()));
            } else {
                d.shutdown();
                assert!(self.sim.lock().unwrap().is_none());
            }
        }
        let _ = std::fs::remove_dir_all(&self.dir);
        let _ = &self.clock;
    }
}

fn wait(c: &LocalClient, secs: u64, pred: impl FnMut(&StateDoc) -> bool) -> StateDoc {
    match c.wait_state(Duration::from_secs(secs), pred) {
        Some(d) => d,
        None => panic!("state not reached within {secs} s: {:#?}", c.state()),
    }
}

fn gcode(c: &LocalClient, line: &str) -> Result<OutputResult, ApiError> {
    c.call(Call::GcodeRun(GcodeRunParams { line: line.into() }))
        .map(|v| serde_json::from_value(v).unwrap())
}

fn run(line: &str) -> Call {
    Call::JobStart(JobStartParams {
        file: String::new(),
        run: Some(line.into()),
    })
}

#[test]
fn the_pa_tower_runs_as_the_job_under_the_daemon() {
    let (_r, c) = Rig::up(11, "tower");
    c.call(Call::MachineEnable).unwrap();
    for l in ["G28", "M104 S205", "M109 S205"] {
        gcode(&c, l).unwrap();
    }
    c.call(Call::Subscribe(TopicsParams {
        topics: vec![Topic::Job],
    }))
    .unwrap();
    let line = "PA_TOWER START=0.02 END=0.1 HEIGHT=3 LAYER=0.3 SIZE=20 FEED=40";
    c.call(run(line)).unwrap();
    let d = c.state().unwrap();
    assert_eq!(d.summary, Summary::Printing, "{d:?}");
    assert_eq!(d.job.as_ref().map(|j| j.name.as_str()), Some(line));
    let d = wait(&c, 1200, |d| d.job.is_none());
    let last = d.last_job.as_ref().expect("last_job");
    assert_eq!(last.status.state, "done", "{:?}", last.output);
    assert_eq!(last.status.progress, Some(1.0));
    assert!(
        last.output
            .iter()
            .any(|o| o.starts_with("PA tower done: 10 layers")),
        "{:?}",
        last.output
    );
    // Progress in the job notifications rises from 0 to 1.
    let ps: Vec<f64> = c
        .take_notifications()
        .into_iter()
        .filter_map(|n| match n {
            Notification::Job(j) => j.progress,
            _ => None,
        })
        .collect();
    assert!(ps.first().is_some_and(|p| *p < 0.2), "{ps:?}");
    assert!(ps.windows(2).all(|w| w[1] >= w[0]), "{ps:?}");
    assert!(ps.iter().any(|p| *p > 0.3 && *p < 0.9), "{ps:?}");
    gcode(&c, "M104 S0").unwrap();
}

#[test]
fn a_macro_from_the_console_and_job_start_refusals() {
    let (_r, c) = Rig::up(12, "console");
    c.call(Call::MachineEnable).unwrap();
    // Heating and homing are the caller's: unhomed, the tower's first
    // move is refused, with the macro's location in the message.
    let e = gcode(&c, "PA_TOWER HEIGHT=2").unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e:?}");
    assert!(
        e.message.contains("PA_TOWER (") && e.message.contains("ender3-skr-mini-eddy.kdl:"),
        "{}",
        e.message
    );
    let e = gcode(&c, "PA_TOWER SIZE=400").unwrap_err();
    assert!(e.message.contains("above its maximum"), "{}", e.message);
    // `run` takes one macro call.
    let e = c.call(run("G28")).unwrap_err();
    assert_eq!(e.code, ErrorCode::BadRequest, "{e:?}");
    let e = c
        .call(Call::JobStart(JobStartParams {
            file: "a.gcode".into(),
            run: Some("PA_TOWER".into()),
        }))
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::BadRequest, "{e:?}");
    assert_eq!(c.state().unwrap().summary, Summary::Idle);
    // The list for front ends: hidden macros listed, with their hints.
    let l: kiseki_api::MacrosResult =
        serde_json::from_value(c.call(Call::MacrosList).unwrap()).unwrap();
    let spin = l.macros.iter().find(|m| m.name == "SPIN").unwrap();
    assert!(!spin.visible);
    assert_eq!(spin.group.as_deref(), Some("test"));
    let t = l.macros.iter().find(|m| m.name == "PA_TOWER").unwrap();
    assert!(t.visible);
    assert_eq!(t.group.as_deref(), Some("calibration"));
    let start = &t.params[0];
    assert_eq!(
        (
            start.name.as_str(),
            start.ty.as_str(),
            start.default.as_deref()
        ),
        ("START", "number", Some("0"))
    );
    assert_eq!(start.max.as_deref(), Some("2"));
    assert!(!start.required);
    assert_eq!(
        start.description.as_deref(),
        Some("Pressure advance at the first layer, s")
    );
    let say = l.macros.iter().find(|m| m.name == "SAY").unwrap();
    assert!(say.params[0].required);
    assert_eq!(say.params[0].description.as_deref(), Some("What to say"));
    // A job of one call with a quoted value is checked before it starts.
    let e = c.call(run(r#"SAY T="open"#)).unwrap_err();
    assert!(e.message.contains("unterminated"), "{e:?}");
    // The console path: a quoted value with spaces.
    let o = gcode(&c, r#"SAY T="Hello World""#).unwrap();
    assert!(format!("{o:?}").contains("Hello World"), "{o:?}");
    // `gcode.batch` takes the same path: a quoted value, and `( )`
    // comments before the word (review of ksk-cf0f, not covered there).
    let b: kiseki_api::BatchResult = serde_json::from_value(
        c.call(Call::GcodeBatch(kiseki_api::GcodeBatchParams {
            lines: vec![
                r#"SAY T="a ; b""#.into(),
                "(note) SAY T=two".into(),
                "N5 (c) SET_FAN_SPEED FAN=part SPEED=0".into(),
                "(c) M400".into(),
            ],
            stats: false,
        }))
        .unwrap(),
    )
    .unwrap();
    assert_eq!(b.failed, None, "{b:?}");
    assert_eq!(b.lines, 4, "{b:?}");
    let texts: Vec<&str> = b.output.iter().map(|o| o.text.as_str()).collect();
    assert!(texts.contains(&"a ; b") && texts.contains(&"two"), "{b:?}");
    assert!(
        t.params
            .iter()
            .any(|p| p.default.as_deref().is_some_and(|d| d.starts_with('{')))
    );
}

/// `machine.abort` reaches a console macro between its lines: the macro
/// ends `cancelled` long before its 500 s of dwells.
#[test]
fn machine_abort_ends_a_console_macro() {
    let (r, c) = Rig::up(13, "abort");
    c.call(Call::MachineEnable).unwrap();
    let t0 = r.clock.now();
    let id = c.send(Call::GcodeRun(GcodeRunParams {
        line: "SPIN".into(),
    }));
    r.clock.sleep(Duration::from_secs(2));
    c.call(Call::MachineAbort).unwrap();
    let resp = c.wait(Some(id), Duration::from_secs(30)).expect("answer");
    let e = resp.error.expect("an error");
    assert_eq!(e.code, ErrorCode::Cancelled, "{e:?}");
    assert!(r.clock.elapsed(t0) < Duration::from_secs(20));
    assert_eq!(c.state().unwrap().summary, Summary::Idle);
}

// ------------------------------------------------ builtin heater commands

/// The heater-command fixture (`configs/sim/trident-chamber-heat.kdl`):
/// heaters `hotend`, `bed`, `chamber_heat` (main:HE1/TH0, max 80 °C) and
/// the standalone sensor `chamber` (main:TH1) at ambient.
fn chamber_config() -> PrinterConfig {
    PrinterConfig::load(
        root().join("configs/sim/trident-chamber-heat.kdl"),
        &LoadOptions {
            board_dirs: vec![root().join("configs/boards")],
            ..Default::default()
        },
    )
    .unwrap()
}

fn chamber(seed: u64, tag: &str, files: &[(&str, &str)]) -> (Rig, LocalClient) {
    let (r, c) = Rig::with(seed, tag, chamber_config(), files);
    c.call(Call::MachineEnable).unwrap();
    (r, c)
}

fn target(d: &StateDoc, name: &str) -> f64 {
    d.heaters.iter().find(|h| h.name == name).unwrap().target
}

fn all_targets_zero(d: &StateDoc) -> bool {
    d.heaters.iter().all(|h| h.target == 0.0)
}

fn start(c: &LocalClient, file: &str) {
    c.call(Call::JobStart(JobStartParams {
        file: file.into(),
        run: None,
    }))
    .unwrap();
}

/// The job's `waiting` text, if a job runs.
fn waiting(d: &StateDoc) -> Option<&str> {
    d.job.as_ref().and_then(|j| j.waiting.as_deref())
}

/// The machine's thermal hardware on device `dev` of the simulator.
fn thermal(r: &Rig, dev: usize) -> std::sync::Arc<std::sync::Mutex<kiseki_sim::SimThermal>> {
    r.sim
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .device(dev)
        .thermal()
}

/// A console wait that is in range at once, as a responsiveness probe.
fn console_wait_ok(c: &LocalClient) {
    let o = gcode(c, "TEMPERATURE_WAIT SENSOR=chamber MAXIMUM=100").unwrap();
    assert!(o.output.is_empty(), "{o:?}");
}

/// The three commands from the idle console: no output on success, the
/// heater wait takes virtual time, all-off zeroes every target; the
/// errors name the kind and list only that kind.
#[test]
fn heater_builtins_in_the_idle_console() {
    let (r, c) = chamber(21, "hb-console", &[]);
    let o = gcode(&c, "SET_HEATER_TEMPERATURE HEATER=chamber_heat TARGET=45").unwrap();
    assert!(o.output.is_empty(), "{o:?}");
    assert_eq!(target(&c.state().unwrap(), "chamber_heat"), 45.0);
    let t0 = r.clock.now();
    let o = gcode(
        &c,
        "TEMPERATURE_WAIT HEATER=chamber_heat MINIMUM=35 MAXIMUM=46",
    )
    .unwrap();
    assert!(o.output.is_empty(), "{o:?}");
    assert!(r.clock.elapsed(t0) > Duration::from_secs(2));
    gcode(&c, "TEMPERATURE_WAIT SENSOR=chamber MINIMUM=20 MAXIMUM=30").unwrap();
    gcode(&c, "SET_HEATER_TEMPERATURE HEATER=bed TARGET=30").unwrap();
    let o = gcode(&c, "TURN_OFF_HEATERS").unwrap();
    assert!(o.output.is_empty(), "{o:?}");
    assert!(all_targets_zero(&c.state().unwrap()));
    for (line, want) in [
        (
            "TEMPERATURE_WAIT SENSOR=chamber_heat",
            "no sensor `chamber_heat` (sensors: chamber",
        ),
        (
            "TEMPERATURE_WAIT HEATER=chamber",
            "no heater `chamber` (heaters: hotend, bed, chamber_heat)",
        ),
        (
            "TEMPERATURE_WAIT SENSOR=chamber HEATER=bed",
            "supply exactly one of SENSOR or HEATER",
        ),
        ("SET_HEATER_TEMPERATURE HEATER=chamber_heat TARGET=81", "80"),
        (
            "SET_HEATER_TEMPERATURE HEATER=chamber_heat TARGET=\"40\"",
            "quoted",
        ),
        ("TURN_OFF_HEATERS NOW=1", "takes no parameters"),
    ] {
        let e = gcode(&c, line).unwrap_err();
        assert!(e.message.contains(want), "{line}: {e:?}");
    }
    assert!(
        all_targets_zero(&c.state().unwrap()),
        "refusals change nothing"
    );
    // A wait that times out is not reachable here in reasonable virtual
    // time (30 min); the job test covers the deadline.
    console_wait_ok(&c);
    assert_eq!(c.state().unwrap().summary, Summary::Idle);
}

/// A job with the three commands; while its wait runs, lines injected
/// from the console follow the extrusion guard, a wait is refused, a
/// pause shows the wait in the status, all-off is allowed when paused;
/// after resume a new set lets the wait finish and the following lines
/// run.
#[test]
fn heater_builtins_in_a_job_with_injection_and_pause() {
    let text = "SET_HEATER_TEMPERATURE HEATER=chamber_heat TARGET=45\n\
                TEMPERATURE_WAIT HEATER=chamber_heat MINIMUM=35 MAXIMUM=46\n\
                SET_HEATER_TEMPERATURE HEATER=bed TARGET=25\n\
                TURN_OFF_HEATERS\n";
    let (r, c) = chamber(22, "hb-job", &[("heat.gcode", text)]);
    start(&c, "heat.gcode");
    let d = wait(&c, 30, |d| waiting(d).is_some());
    assert_eq!(waiting(&d), Some("waiting for heater chamber_heat"));
    // Injected while printing.
    let e = gcode(&c, "SET_HEATER_TEMPERATURE HEATER=hotend TARGET=10").unwrap_err();
    assert!(e.message.contains("below the extrusion minimum"), "{e:?}");
    let e = gcode(&c, "TURN_OFF_HEATERS").unwrap_err();
    assert!(
        e.message.contains("pause the job first, or cancel it"),
        "{e:?}"
    );
    let e = gcode(&c, "TEMPERATURE_WAIT SENSOR=chamber MAXIMUM=100").unwrap_err();
    assert!(e.message.contains("not from the console"), "{e:?}");
    assert_eq!(target(&c.state().unwrap(), "chamber_heat"), 45.0);
    gcode(&c, "SET_HEATER_TEMPERATURE HEATER=bed TARGET=20").unwrap();
    assert_eq!(target(&c.state().unwrap(), "bed"), 20.0);
    // Pause in the wait: paused, still naming the source.
    c.call(Call::JobPause).unwrap();
    let d = wait(&c, 30, |d| {
        d.job.as_ref().is_some_and(|j| j.state == "paused")
    });
    assert_eq!(waiting(&d), Some("waiting for heater chamber_heat"));
    let e = gcode(&c, "TEMPERATURE_WAIT SENSOR=chamber MAXIMUM=100").unwrap_err();
    assert!(e.message.contains("not from the console"), "{e:?}");
    gcode(&c, "TURN_OFF_HEATERS").unwrap();
    assert!(all_targets_zero(&c.state().unwrap()));
    r.clock.sleep(Duration::from_secs(2));
    c.call(Call::JobResume).unwrap();
    // The heater is off: the wait goes on until a new set heats it.
    r.clock.sleep(Duration::from_secs(2));
    let d = c.state().unwrap();
    assert_eq!(waiting(&d), Some("waiting for heater chamber_heat"));
    assert_eq!(
        d.job.as_ref().unwrap().read_line,
        2,
        "no line after the wait yet"
    );
    gcode(&c, "SET_HEATER_TEMPERATURE HEATER=chamber_heat TARGET=40").unwrap();
    let d = wait(&c, 300, |d| d.job.is_none());
    let last = d.last_job.as_ref().unwrap();
    assert_eq!(last.status.state, "done", "{:?}", last.output);
    assert_eq!(last.status.line, 4);
    assert!(all_targets_zero(&d));
    console_wait_ok(&c);
}

/// A job's wait ended by cancel, during the wait and during the drain
/// before it: Cancelled (not Failed), no line after the wait runs (its
/// marker target is never set), every heater is off, and a console wait
/// afterwards succeeds. `machine.abort` is refused while a job prints
/// (`job.cancel` ends a job): the wait goes on untouched.
#[test]
fn cancel_during_job_waits_and_abort_refused() {
    let marker = "SET_HEATER_TEMPERATURE HEATER=chamber_heat TARGET=50\n";
    let waits = format!("TEMPERATURE_WAIT SENSOR=chamber MINIMUM=200\n{marker}");
    let drain = format!("G4 S5\n{waits}");
    let (r, c) = chamber(
        23,
        "hb-stop",
        &[("wait.gcode", &waits), ("drain.gcode", &drain)],
    );
    for file in ["wait.gcode", "drain.gcode"] {
        gcode(&c, "SET_HEATER_TEMPERATURE HEATER=bed TARGET=30").unwrap();
        start(&c, file);
        wait(&c, 30, |d| waiting(d).is_some());
        r.clock.sleep(Duration::from_secs(1));
        let e = c.call(Call::MachineAbort).unwrap_err();
        assert_eq!(e.code, ErrorCode::State, "{e:?}");
        r.clock.sleep(Duration::from_secs(1));
        let d = c.state().unwrap();
        assert_eq!(waiting(&d), Some("waiting for sensor chamber"), "{file}");
        assert_eq!(target(&d, "bed"), 30.0);
        let t0 = r.clock.now();
        c.call(Call::JobCancel).unwrap();
        let d = wait(&c, 30, |d| d.job.is_none());
        assert!(r.clock.elapsed(t0) < Duration::from_secs(3), "{file}");
        let last = d.last_job.as_ref().unwrap();
        assert_eq!(last.status.state, "cancelled", "{file}: {last:?}");
        assert!(all_targets_zero(&d), "{file}: {:?}", d.heaters);
        assert_eq!(d.summary, Summary::Idle, "{file}");
        console_wait_ok(&c);
        assert_eq!(
            target(&c.state().unwrap(), "chamber_heat"),
            0.0,
            "no marker"
        );
    }
}

/// `machine.abort` during a console wait: the line ends with the
/// `aborted` error, every heater is off, no fault; the next console wait
/// succeeds.
#[test]
fn machine_abort_during_a_console_wait() {
    let (r, c) = chamber(24, "hb-abort", &[]);
    gcode(&c, "SET_HEATER_TEMPERATURE HEATER=chamber_heat TARGET=40").unwrap();
    gcode(&c, "SET_HEATER_TEMPERATURE HEATER=bed TARGET=30").unwrap();
    let id = c.send(Call::GcodeRun(GcodeRunParams {
        line: "TEMPERATURE_WAIT SENSOR=chamber MINIMUM=200".into(),
    }));
    r.clock.sleep(Duration::from_secs(2));
    let t0 = r.clock.now();
    c.call(Call::MachineAbort).unwrap();
    let resp = c.wait(Some(id), Duration::from_secs(30)).expect("answer");
    assert!(r.clock.elapsed(t0) < Duration::from_secs(2));
    let e = resp.error.expect("an error");
    assert!(
        e.message.contains("wait for sensor `chamber` aborted"),
        "{e:?}"
    );
    let d = c.state().unwrap();
    assert!(all_targets_zero(&d), "{:?}", d.heaters);
    assert_eq!(d.summary, Summary::Idle);
    console_wait_ok(&c);
    gcode(&c, "SET_HEATER_TEMPERATURE HEATER=chamber_heat TARGET=30").unwrap();
    assert_eq!(target(&c.state().unwrap(), "chamber_heat"), 30.0);
}

/// A machine fault during a job's wait (the waited heater's thermistor
/// shorted): the job fails, the daemon is faulted, the line after the
/// wait never runs, every target is 0.
#[test]
fn machine_fault_during_a_job_wait() {
    let text = "SET_HEATER_TEMPERATURE HEATER=chamber_heat TARGET=45\n\
                TEMPERATURE_WAIT HEATER=chamber_heat MINIMUM=79\n\
                SET_HEATER_TEMPERATURE HEATER=bed TARGET=50\n";
    let (r, c) = chamber(25, "hb-fault", &[("fault.gcode", text)]);
    let cfg = chamber_config();
    let hc = cfg
        .heaters
        .iter()
        .find(|h| h.name == "chamber_heat")
        .unwrap();
    start(&c, "fault.gcode");
    wait(&c, 30, |d| waiting(d).is_some());
    r.clock.sleep(Duration::from_secs(1));
    let th = thermal(&r, hc.output.device);
    th.lock().unwrap().channel_fault[usize::from(hc.sensor.index)] =
        Some(kiseki_sim::ChannelFault::Short);
    let d = wait(&c, 30, |d| d.summary == Summary::Faulted && d.job.is_none());
    let last = d.last_job.as_ref().unwrap();
    assert_eq!(last.status.state, "failed", "{last:?}");
    assert_eq!(last.status.read_line, 2, "no line after the wait");
    assert!(all_targets_zero(&d), "{:?}", d.heaters);
    // Faulted: the console refuses heat until a recover.
    assert!(gcode(&c, "SET_HEATER_TEMPERATURE HEATER=bed TARGET=30").is_err());
    th.lock().unwrap().channel_fault[usize::from(hc.sensor.index)] = None;
    r.clock.sleep(Duration::from_secs(1));
    c.call(Call::MachineRecover).unwrap();
    c.call(Call::MachineEnable).unwrap();
    console_wait_ok(&c);
}

/// `session.reconnect` asked during a console wait is queued behind the
/// line, not run inside it: the wait goes on until `machine.abort` ends it
/// (`aborted`, heaters off), then the reconnect runs and the new session
/// starts with every target 0; a console wait succeeds. Then a daemon
/// shutdown during a console wait answers the line and ends within the
/// halt bound.
#[test]
fn reconnect_and_shutdown_during_a_console_wait() {
    let (mut r, c) = chamber(26, "hb-restart", &[]);
    gcode(&c, "SET_HEATER_TEMPERATURE HEATER=chamber_heat TARGET=40").unwrap();
    let id = c.send(Call::GcodeRun(GcodeRunParams {
        line: "TEMPERATURE_WAIT SENSOR=chamber MINIMUM=200".into(),
    }));
    r.clock.sleep(Duration::from_secs(1));
    let rc = c.send(Call::SessionReconnect);
    assert!(
        c.wait(Some(rc), Duration::from_secs(3)).is_none(),
        "the reconnect waits behind the line"
    );
    assert_eq!(target(&c.state().unwrap(), "chamber_heat"), 40.0);
    c.call(Call::MachineAbort).unwrap();
    let resp = c.wait(Some(id), Duration::from_secs(30)).expect("answer");
    let e = resp.error.expect("the wait ends with an error");
    assert!(e.message.contains("aborted"), "{e:?}");
    let resp = c.wait(Some(rc), Duration::from_secs(60)).expect("answer");
    assert!(resp.error.is_none(), "{resp:?}");
    let d = wait(&c, 60, |d| d.summary == Summary::Idle);
    assert!(all_targets_zero(&d), "{:?}", d.heaters);
    c.call(Call::MachineEnable).unwrap();
    console_wait_ok(&c);
    // Shutdown during a wait: answered, bounded.
    gcode(&c, "SET_HEATER_TEMPERATURE HEATER=chamber_heat TARGET=40").unwrap();
    let id = c.send(Call::GcodeRun(GcodeRunParams {
        line: "TEMPERATURE_WAIT SENSOR=chamber MINIMUM=200".into(),
    }));
    r.clock.sleep(Duration::from_secs(1));
    let t0 = r.clock.now();
    r.daemon.take().unwrap().shutdown();
    assert!(r.clock.elapsed(t0) < Duration::from_millis(1500));
    let resp = c.wait(Some(id), Duration::from_secs(5)).expect("answered");
    assert!(resp.error.is_some(), "{resp:?}");
    assert!(r.sim.lock().unwrap().is_none());
}

/// The example plugin (`configs/sim/ender3-plugin.kdl`): nothing
/// serves it, so each of its commands fails as a command (from the
/// console, from a macro, in a file job) and the machine stays ready;
/// `macros.list` carries its commands beside the macros.
#[test]
fn a_plugin_command_without_a_host_fails_as_a_command() {
    let cfg = PrinterConfig::load(
        root().join("configs/sim/ender3-plugin.kdl"),
        &LoadOptions {
            board_dirs: vec![root().join("configs/boards")],
            ..Default::default()
        },
    )
    .unwrap();
    let cfg = kiseki_machine::sim::with_model_calibration(cfg);
    let (_r, c) = Rig::with(
        31,
        "plugin",
        cfg,
        &[("p.gcode", "G4 P10\nEXAMPLE_RESET\nG4 P10\n")],
    );
    c.call(Call::MachineEnable).unwrap();
    let e = gcode(&c, "EXAMPLE_SWEEP AXIS=y").unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e:?}");
    assert!(
        e.message
            .contains("EXAMPLE_SWEEP: plugin example is not running"),
        "{}",
        e.message
    );
    // From a macro: the line fails, so the macro does, naming where.
    let e = gcode(&c, "SWEEP_X").unwrap_err();
    assert!(
        e.message.contains("plugin example is not running") && e.message.contains("SWEEP_X ("),
        "{}",
        e.message
    );
    // Its object is read at run time: without its program it has no values.
    let e = gcode(&c, "EXAMPLE_IDLE").unwrap_err();
    assert!(
        e.message.contains("printer.ext.example.busy: no value now"),
        "{}",
        e.message
    );
    // Nothing of it is a fault.
    assert_eq!(c.state().unwrap().summary, Summary::Idle);
    // In a file job: the job fails at that line.
    start(&c, "p.gcode");
    let d = wait(&c, 60, |d| d.job.is_none());
    let last = d.last_job.as_ref().expect("last_job");
    assert_eq!(last.status.state, "failed", "{last:?}");
    assert!(
        format!("{last:?}").contains("plugin example is not running"),
        "{last:?}"
    );
    assert_eq!(d.summary, Summary::Idle, "{d:?}");
    // `job.start {run}` with a plugin command: the same refusal as the
    // console's, not "does not call a macro".
    let e = c
        .call(Call::JobStart(JobStartParams {
            file: String::new(),
            run: Some("EXAMPLE_SWEEP AXIS=x".into()),
        }))
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e:?}");
    assert!(
        e.message
            .contains("EXAMPLE_SWEEP: plugin example is not running"),
        "{}",
        e.message
    );
    // `gcode.batch`: the second line fails, the first ran.
    let b: kiseki_api::BatchResult = serde_json::from_value(
        c.call(Call::GcodeBatch(kiseki_api::GcodeBatchParams {
            lines: vec!["G4 P10".into(), "EXAMPLE_RESET".into()],
            stats: false,
        }))
        .unwrap(),
    )
    .unwrap();
    let f = b.failed.expect("the plugin line fails");
    assert_eq!(f.line, 2);
    assert!(
        f.error.message.contains("plugin example is not running"),
        "{f:?}"
    );
    assert_eq!(c.state().unwrap().summary, Summary::Idle);
    // A lower-case console call too.
    let e = gcode(&c, "example_reset").unwrap_err();
    assert!(
        e.message.contains("plugin example is not running"),
        "{}",
        e.message
    );
    // The list for front ends: plugin commands with their parameters.
    let l: kiseki_api::MacrosResult =
        serde_json::from_value(c.call(Call::MacrosList).unwrap()).unwrap();
    let s = l.macros.iter().find(|m| m.name == "EXAMPLE_SWEEP").unwrap();
    assert_eq!(s.plugin.as_deref(), Some("example"));
    assert_eq!(s.group.as_deref(), Some("calibration"));
    assert_eq!(s.params[2].name, "FREQ_END");
    assert_eq!(s.params[2].max.as_deref(), Some("200"));
    let r = l.macros.iter().find(|m| m.name == "EXAMPLE_RESET").unwrap();
    assert!(!r.visible);
    let m = l.macros.iter().find(|m| m.name == "SWEEP_X").unwrap();
    assert_eq!(m.plugin, None);
}

/// `M112` in a macro is the emergency stop: only when its line is reached,
/// from the console and, called from the console, while a job prints.
#[test]
fn m112_in_a_macro_is_an_estop() {
    let slow = "G28\nG1 X20 Y20 F6000\nG1 X200 Y200 F300\nG1 X20 Y20\n";
    let (r, c) = Rig::with(72, "m112", config("m112"), &[("slow.gcode", slow)]);
    c.call(Call::MachineEnable).unwrap();
    for printing in [false, true] {
        if printing {
            c.call(Call::JobStart(JobStartParams {
                file: "slow.gcode".into(),
                run: None,
            }))
            .unwrap();
            wait(&c, 600, |d| {
                d.job.as_ref().is_some_and(|j| j.read_line >= 3)
            });
        }
        gcode(&c, "GUARD").unwrap();
        assert_ne!(c.state().unwrap().summary, Summary::Faulted);
        let e = gcode(&c, "GUARD STOP=1").unwrap_err();
        assert!(e.message.contains("M112"), "{e:?}");
        wait(&c, 5, |d| d.summary == Summary::Faulted && d.job.is_none());
        // Latched: only `recover` clears it.
        gcode(&c, "M999").unwrap_err();
        c.call(Call::MachineRecover).unwrap();
        assert_eq!(c.state().unwrap().summary, Summary::Idle);
    }
    drop(r);
}
