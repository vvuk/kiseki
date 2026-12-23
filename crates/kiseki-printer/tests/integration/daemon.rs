// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The daemon core on the simulated Ender 3 config, in virtual time,
//! driven through in-process clients (`LocalClient`): no sockets, no real
//! time, deterministic.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_api::{
    ApiError, Call, ErrorCode, EstopResult, FilesResult, GcodeRunParams, HomeParams,
    JobStartParams, JobStartResult, Level, Notification, OutputResult, StateDoc, Summary, Topic,
    TopicsParams,
    objects::{Mirror, ObjectsGetResult, ObjectsListResult, ObjectsSubscribeParams},
};
use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_gcode::testprint::{Heat, TestPrint, generate};
use kiseki_machine::sim::SimOptions;
use kiseki_printer::{Daemon, DaemonOptions, LocalClient, SimSlot, Sink};
use kiseki_time::Clock;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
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

/// A heated test print of `layers` layers.
fn program(layers: u32) -> String {
    generate(&TestPrint {
        layers,
        centre: [110.0, 110.0],
        radius: 8.0,
        chord: 0.4,
        heat: Some(Heat {
            bed: 60.0,
            hotend: 205.0,
        }),
    })
}

static DIRS: AtomicU32 = AtomicU32::new(0);

struct Rig {
    clock: Clock,
    daemon: Option<Daemon>,
    sim: SimSlot,
    dir: PathBuf,
}

impl Rig {
    /// A daemon on a simulated printer in a new virtual world, with
    /// `files` in its G-code directory. Returns before bring-up ends.
    fn new(seed: u64, files: &[(&str, &str)]) -> Rig {
        Rig::new_with(seed, files, "ender3-skr-mini-test-fixture", config())
    }

    /// As [`Rig::new`] on the printer config `cfg` named `name`.
    fn new_with(seed: u64, files: &[(&str, &str)], name: &str, cfg: PrinterConfig) -> Rig {
        let dir = std::env::temp_dir().join(format!(
            "kiseki-printer-test-{}-{}",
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
        let mut opts = DaemonOptions::new(name, Ok(cfg), source, &dir);
        opts.job_status_interval = Duration::from_millis(100);
        let daemon = Daemon::spawn(&clock, opts).unwrap();
        Rig {
            clock,
            daemon: Some(daemon),
            sim,
            dir,
        }
    }

    /// As [`Rig::new`], brought up to `idle`.
    fn up(seed: u64, files: &[(&str, &str)]) -> (Rig, LocalClient) {
        let r = Rig::new(seed, files);
        let c = r.client();
        let d = wait(&c, 30, |d| d.summary != Summary::Connecting);
        assert_eq!(d.summary, Summary::Idle, "{d:?}");
        (r, c)
    }

    fn client(&self) -> LocalClient {
        self.daemon.as_ref().unwrap().handle().client()
    }

    fn sleep(&self, ms: u64) {
        self.clock.sleep(Duration::from_millis(ms));
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        if let Some(d) = self.daemon.take() {
            if std::thread::panicking() {
                // A failed test: still end the daemon in order (its
                // threads own the machine), without a second panic.
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| d.shutdown()));
            } else {
                d.shutdown();
                assert!(
                    self.sim.lock().unwrap().is_none(),
                    "the simulator was not stopped"
                );
            }
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Wait up to `secs` of virtual time for a state.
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

fn home(c: &LocalClient) {
    c.call(Call::MachineEnable).unwrap();
    c.call(Call::MachineHome(HomeParams::default())).unwrap();
}

fn start(c: &LocalClient, file: &str) -> Result<JobStartResult, ApiError> {
    c.call(Call::JobStart(JobStartParams {
        file: file.into(),
        run: None,
    }))
    .map(|v| serde_json::from_value(v).unwrap())
}

fn estop(c: &LocalClient) -> EstopResult {
    serde_json::from_value(c.call(Call::Estop).unwrap()).unwrap()
}

fn machine(d: &StateDoc) -> &kiseki_api::MachineState {
    d.machine.as_ref().expect("a machine")
}

fn job_line(d: &StateDoc) -> u64 {
    d.job.as_ref().map_or(0, |j| j.read_line)
}

#[test]
fn bring_up_reaches_idle() {
    let r = Rig::new(1, &[]);
    let c = r.client();
    let h = c.hello().unwrap();
    assert_eq!((h.kind.as_str(), h.api), ("hello", kiseki_api::API_VERSION));
    assert_eq!(h.printer, "ender3-skr-mini-test-fixture");
    assert_eq!(h.instance.len(), 16);
    assert!(h.methods.iter().any(|m| m == "estop"));
    // The API answers during bring-up; nothing queues.
    let d = c.state().unwrap();
    assert_eq!(d.summary, Summary::Connecting);
    let e = gcode(&c, "M114").unwrap_err();
    assert_eq!(
        (e.code, e.summary),
        (ErrorCode::State, Some(Summary::Connecting))
    );
    let d = wait(&c, 30, |d| d.summary == Summary::Idle);
    assert_eq!(d.session, kiseki_api::Session::Up);
    assert!(d.config.ok);
    let m = machine(&d);
    assert_eq!(m.state, "configured");
    assert_eq!(m.homed, [false; 3]);
    assert_eq!(m.devices.len(), 1);
    assert!(
        d.heaters
            .iter()
            .any(|h| h.name == "hotend" && h.target == 0.0)
    );
    assert_eq!((d.job, d.last_job), (None, None));
    assert!(d.ext.is_empty());
    println!("idle {:.3} s after the start", d.t_s);
}

#[test]
fn a_config_that_does_not_load_leaves_the_api_up() {
    let clock = kiseki_time::World::new(1);
    let (source, sim) = kiseki_printer::sim_source(SimOptions {
        clock: Some(clock.clone()),
        ..SimOptions::default()
    });
    let opts = DaemonOptions::new(
        "broken",
        Err(vec!["broken.kdl:3:1: error: unknown node `stepers`".into()]),
        source,
        std::env::temp_dir(),
    );
    let daemon = Daemon::spawn(&clock, opts).unwrap();
    let c = daemon.handle().client();
    let d = c.state().unwrap();
    assert_eq!(d.summary, Summary::ConfigError);
    assert_eq!((d.config.ok, d.config.errors.len()), (false, 1));
    assert!(d.machine.is_none());
    let e = gcode(&c, "G28").unwrap_err();
    assert_eq!(
        (e.code, e.summary),
        (ErrorCode::State, Some(Summary::ConfigError))
    );
    // estop only latches: no machine can come.
    assert_eq!(
        estop(&c),
        EstopResult {
            halted: false,
            pending: false,
            dropped: 0
        }
    );
    assert!(sim.lock().unwrap().is_none());
    drop(c);
    daemon.shutdown();
}

#[test]
fn console_gcode_moves_the_machine() {
    let (r, c) = Rig::up(2, &[]);
    // Machine rules apply: no motion before the motors are enabled.
    let e = gcode(&c, "G1 X50 F6000").unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e}");
    let o = gcode(&c, "M17").unwrap();
    assert!(o.machine.starts_with("ready"), "{}", o.machine);
    // A typed call is the same path as its G-code.
    let v = c.call(Call::MachineHome(HomeParams {
        axes: vec!["x".into(), "y".into()],
    }));
    assert!(v.is_ok(), "{v:?}");
    assert_eq!(machine(&c.state().unwrap()).homed, [true, true, false]);
    let e = c
        .call(Call::MachineHome(HomeParams {
            axes: vec!["w".into()],
        }))
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::BadRequest);
    gcode(&c, "G28 Z").unwrap();
    // The answer comes when the motion has finished: the state shows it.
    gcode(&c, "G1 X50 Y60 Z5 F6000").unwrap();
    let d = c.state().unwrap();
    let p = machine(&d).position;
    for (got, want) in p.iter().zip([50.0, 60.0, 5.0]) {
        assert!((got.unwrap() - want).abs() < 0.02, "{p:?}");
    }
    let phys = r.sim.lock().unwrap().as_ref().unwrap().toolhead();
    assert!(
        (phys[0] - 50.0).abs() < 0.02 && (phys[1] - 60.0).abs() < 0.02,
        "{phys:?}"
    );
    // Modal state lives in the daemon, across requests.
    gcode(&c, "G91").unwrap();
    gcode(&c, "G1 X10").unwrap();
    gcode(&c, "G90").unwrap();
    let o = gcode(&c, "M114").unwrap();
    assert!(o.output[0].contains("X:60.000"), "{:?}", o.output);
    // A line that does not parse and an unknown command are refused; the
    // daemon goes on.
    assert_eq!(gcode(&c, "G1 Xabc").unwrap_err().code, ErrorCode::Refused);
    assert_eq!(
        gcode(&c, "FROBNICATE").unwrap_err().code,
        ErrorCode::Refused
    );
    // Outside the travel: refused by the machine, nothing moved.
    assert_eq!(gcode(&c, "G1 X5000").unwrap_err().code, ErrorCode::Refused);
    let d = c.state().unwrap();
    assert_eq!(d.summary, Summary::Idle);
    assert!((machine(&d).position[0].unwrap() - 60.0).abs() < 0.02);
    c.call(Call::MachineDisable).unwrap();
    let d = c.state().unwrap();
    assert_eq!(
        (machine(&d).state.as_str(), machine(&d).homed),
        ("configured", [false; 3])
    );
}

#[test]
fn a_print_starts_reports_progress_and_finishes() {
    let text = program(2);
    let (r, c) = Rig::up(3, &[("ring.gcode", &text), ("notes.txt", "x")]);
    let f: FilesResult = serde_json::from_value(c.call(Call::FilesList).unwrap()).unwrap();
    assert_eq!(f.files.len(), 1);
    assert_eq!(
        (f.files[0].name.as_str(), f.files[0].size),
        ("ring.gcode", text.len() as u64)
    );
    // Names are single path components inside the directory.
    assert_eq!(
        start(&c, "../ring.gcode").unwrap_err().code,
        ErrorCode::BadRequest
    );
    assert_eq!(
        start(&c, "missing.gcode").unwrap_err().code,
        ErrorCode::NotFound
    );
    assert_eq!(c.state().unwrap().summary, Summary::Idle);

    c.call(Call::Subscribe(TopicsParams {
        topics: vec![Topic::Job, Topic::Event],
    }))
    .unwrap();
    // The motors are released: job.start enables them, as the CLI's print.
    let s = start(&c, "ring.gcode").unwrap();
    assert_eq!(s.total_lines, Some(text.lines().count() as u64));
    assert_eq!(s.total_bytes, Some(text.len() as u64));
    let d = c.state().unwrap();
    assert_eq!(d.summary, Summary::Printing, "{d:?}");
    assert_eq!(d.queue.running.as_deref(), Some("job.start"));
    let d = wait(&c, 900, |d| d.job.is_none());
    assert_eq!(d.summary, Summary::Idle);
    let last = d.last_job.as_ref().expect("last_job");
    assert_eq!(last.status.state, "done", "{:?}", last.output);
    assert_eq!(Some(last.status.line), last.status.total_lines);
    assert_eq!(last.status.progress, Some(1.0));
    assert_eq!(last.status.layer, Some(2));
    assert!(d.heaters.iter().all(|h| h.target == 0.0), "{:?}", d.heaters);
    assert_eq!(d.queue.running, None);

    let notes = c.take_notifications();
    let jobs: Vec<_> = notes
        .iter()
        .filter_map(|n| match n {
            Notification::Job(j) => Some(j),
            _ => None,
        })
        .collect();
    assert!(jobs.len() > 20, "{} job notifications", jobs.len());
    assert!(
        jobs.windows(2)
            .all(|w| w[0].line <= w[1].line && w[0].elapsed_s <= w[1].elapsed_s)
    );
    assert!(
        jobs.iter().any(|j| j.line < j.read_line),
        "executed lags read"
    );
    assert!(
        jobs.iter()
            .any(|j| j.waiting.as_deref() == Some("heating hotend"))
    );
    assert!(
        jobs.iter()
            .any(|j| j.progress.is_some_and(|p| p > 0.2 && p < 0.8))
    );
    assert_eq!(jobs.last().unwrap().state, "done");
    let events: Vec<_> = notes
        .iter()
        .filter_map(|n| match n {
            Notification::Event(e) => Some(e.message.as_str()),
            _ => None,
        })
        .collect();
    for want in [
        "state: idle -> printing",
        "job ring.gcode: started",
        "job ring.gcode: done",
        "state: printing -> idle",
    ] {
        assert!(events.contains(&want), "no `{want}` in {events:?}");
    }
    // The console goes on after the job (the file's end code released
    // the motors).
    gcode(&c, "M114").unwrap();
    // A second job starts; last_job is cleared at its start.
    start(&c, "ring.gcode").unwrap();
    assert_eq!(c.state().unwrap().last_job, None);
    r.sleep(500);
    c.call(Call::JobCancel).unwrap();
    wait(&c, 30, |d| d.job.is_none());
}

#[test]
fn pause_resume_and_typed_calls_refused_while_printing() {
    let text = program(2);
    let half = text.lines().count() as u64 / 2;
    let (r, c) = Rig::up(4, &[("ring.gcode", &text)]);
    // Nothing to pause yet.
    let e = c.call(Call::JobPause).unwrap_err();
    assert_eq!((e.code, e.summary), (ErrorCode::State, Some(Summary::Idle)));
    start(&c, "ring.gcode").unwrap();
    wait(&c, 600, |d| job_line(d) > half);

    // Decision 7: while a job runs, typed machine calls and a second job
    // are refused at once (not queued behind the job); console lines are
    // given to the job (section 16).
    let t0 = r.clock.now();
    assert!(gcode(&c, "M114").unwrap().output[0].starts_with("X:"));
    for call in [
        Call::MachineHome(HomeParams::default()),
        Call::MachineDisable,
        Call::MachineRecover,
        Call::JobStart(JobStartParams {
            file: "ring.gcode".into(),
            run: None,
        }),
    ] {
        let m = call.method();
        let e = c.call(call).unwrap_err();
        assert_eq!(
            (e.code, e.summary),
            (ErrorCode::State, Some(Summary::Printing)),
            "{m}"
        );
    }
    assert!(r.clock.elapsed(t0) < Duration::from_millis(200));
    assert_eq!(c.call(Call::JobResume).unwrap_err().code, ErrorCode::State);

    c.call(Call::JobPause).unwrap();
    let d = wait(&c, 30, |d| d.summary == Summary::Paused);
    assert_eq!(d.job.as_ref().unwrap().state, "paused");
    assert!(
        d.heaters.iter().any(|h| h.target > 0.0),
        "heaters keep their targets"
    );
    // At rest while paused.
    let p0 = machine(&d).position;
    r.sleep(3000);
    let d = c.state().unwrap();
    assert_eq!((d.summary, machine(&d).position), (Summary::Paused, p0));
    // Console lines while paused (section 16); moves are refused.
    assert!(gcode(&c, "M114").unwrap().output[0].starts_with("X:"));
    let e = gcode(&c, "G1 X10").unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e}");
    let e = c
        .call(Call::MachineHome(HomeParams::default()))
        .unwrap_err();
    assert_eq!(
        (e.code, e.summary),
        (ErrorCode::State, Some(Summary::Paused))
    );
    assert_eq!(c.call(Call::JobPause).unwrap_err().code, ErrorCode::State);

    c.call(Call::JobResume).unwrap();
    wait(&c, 30, |d| d.summary == Summary::Printing);
    let d = wait(&c, 900, |d| d.job.is_none());
    let last = d.last_job.unwrap().status;
    assert_eq!(last.state, "done");
    assert!(last.paused_s >= 3.0, "{}", last.paused_s);
    assert_eq!(d.summary, Summary::Idle);
}

#[test]
fn cancel_ends_the_job_cleanly() {
    let text = program(2);
    let half = text.lines().count() as u64 / 2;
    let (r, c) = Rig::up(5, &[("ring.gcode", &text)]);
    start(&c, "ring.gcode").unwrap();
    wait(&c, 600, |d| job_line(d) > half);
    c.call(Call::JobCancel).unwrap();
    let d = wait(&c, 30, |d| d.job.is_none());
    assert_eq!(d.summary, Summary::Idle);
    let last = d.last_job.as_ref().unwrap();
    assert_eq!(last.status.state, "cancelled");
    assert!(last.status.read_line < text.lines().count() as u64);
    // Motion stopped cleanly: Ready and homed, heaters off.
    let m = machine(&d);
    assert_eq!((m.state.as_str(), m.homed), ("ready", [true; 3]));
    assert!(d.heaters.iter().all(|h| h.target == 0.0));
    r.sleep(300);
    {
        let g = r.sim.lock().unwrap();
        let th = g.as_ref().unwrap().device(0).thermal();
        assert!(th.lock().unwrap().heater_on.iter().all(|on| !on));
    }
    // Nothing to cancel now; the console takes work again.
    assert_eq!(c.call(Call::JobCancel).unwrap_err().code, ErrorCode::State);
    gcode(&c, "G1 X50 Y50 F6000").unwrap();
    assert!((machine(&c.state().unwrap()).position[0].unwrap() - 50.0).abs() < 0.02);
}

/// Emergency stop while a console move runs: the path from the request to
/// every device halted is bounded, the end state is the signal rule's
/// (Faulted, heaters off, motors kept enabled), and nothing recovers by
/// itself.
#[test]
fn estop_mid_move_halts_within_the_bound() {
    let (r, c) = Rig::up(6, &[("ring.gcode", &program(1))]);
    let other = r.client();
    home(&c);
    gcode(&c, "M104 S50").unwrap();
    gcode(&c, "G1 X20 Y20 F6000").unwrap();
    // A long slow move, not waited for: the command thread is busy.
    let mv = c.send(Call::GcodeRun(GcodeRunParams {
        line: "G1 X200 Y200 F1200".into(),
    }));
    r.sleep(2000);
    let before = r.sim.lock().unwrap().as_ref().unwrap().toolhead();
    assert!(before[0] > 25.0 && before[0] < 190.0, "{before:?}");
    assert_eq!(
        c.state().unwrap().queue.running.as_deref(),
        Some("gcode.run")
    );

    // From another client, while the queue is occupied.
    let t0 = r.clock.now();
    let e = estop(&other);
    let took = r.clock.elapsed(t0);
    assert_eq!(
        e,
        EstopResult {
            halted: true,
            pending: false,
            dropped: 0
        }
    );
    // The answer is sent after `Machine::halt` returned: every reachable
    // device has acknowledged its halt. Intake poll (10 ms at most) plus
    // the halt itself; the proposal's target is 100 ms.
    println!(
        "estop: request to halt acknowledged by every device in {:.3} ms of virtual time (simulator, ideal links)",
        took.as_secs_f64() * 1e3
    );
    assert!(took <= Duration::from_millis(100), "{took:?}");
    // The state the answer follows is already the faulted one.
    let d = other.state().unwrap();
    assert_eq!(d.summary, Summary::Faulted);
    let m = machine(&d);
    assert_eq!(m.state, "faulted");
    assert_eq!(
        m.reason.as_deref(),
        Some(kiseki_printer::core::ESTOP_REASON)
    );
    assert_eq!(m.homed, [false; 3]);
    assert!(d.heaters.iter().all(|h| h.target == 0.0), "{:?}", d.heaters);
    // Motors kept enabled: the release is pending, not done.
    assert!(m.release_in_s.is_some() && !m.fault_released, "{m:?}");
    // The move's own answer: the machine faulted under it.
    let resp = c
        .wait(Some(mv), Duration::from_secs(5))
        .expect("the move is answered");
    assert_eq!(resp.error.unwrap().code, ErrorCode::Fault);
    // The toolhead stopped where it was.
    let at = r.sim.lock().unwrap().as_ref().unwrap().toolhead();
    r.sleep(1000);
    let later = r.sim.lock().unwrap().as_ref().unwrap().toolhead();
    assert_eq!(at, later);
    assert!(
        at[0] < 195.0 && (at[0] - before[0]).abs() < 5.0,
        "{before:?} -> {at:?}"
    );
    {
        let g = r.sim.lock().unwrap();
        let th = g.as_ref().unwrap().device(0).thermal();
        assert!(th.lock().unwrap().heater_on.iter().all(|on| !on));
    }

    // Faulted: a second estop halts again (idempotent: the reason and the
    // release timer of the first stay); nothing but recover is taken;
    // nothing recovers by itself.
    let release = m.release_in_s.unwrap();
    assert_eq!(
        estop(&c),
        EstopResult {
            halted: true,
            pending: false,
            dropped: 0
        }
    );
    let d = c.state().unwrap();
    let m = machine(&d);
    assert_eq!(
        m.reason.as_deref(),
        Some(kiseki_printer::core::ESTOP_REASON)
    );
    assert!(m.release_in_s.unwrap() < release, "{m:?}");
    for call in [
        Call::GcodeRun(GcodeRunParams { line: "G28".into() }),
        Call::MachineEnable,
        Call::JobStart(JobStartParams {
            file: "ring.gcode".into(),
            run: None,
        }),
    ] {
        let e = c.call(call).unwrap_err();
        assert_eq!(
            (e.code, e.summary),
            (ErrorCode::State, Some(Summary::Faulted))
        );
    }
    r.sleep(5000);
    assert_eq!(c.state().unwrap().summary, Summary::Faulted);
    // Explicit recover: back to idle, motors still enabled, homing lost.
    c.call(Call::MachineRecover).unwrap();
    let d = c.state().unwrap();
    assert_eq!(d.summary, Summary::Idle);
    assert_eq!(
        (machine(&d).state.as_str(), machine(&d).homed),
        ("ready", [false; 3])
    );
    home(&c);
    gcode(&c, "G1 X30 Y30 F6000").unwrap();
}

#[test]
fn estop_during_a_print_and_while_paused() {
    let text = program(1);
    let (r, c) = Rig::up(7, &[("ring.gcode", &text)]);
    c.call(Call::Subscribe(TopicsParams {
        topics: vec![Topic::Event],
    }))
    .unwrap();
    start(&c, "ring.gcode").unwrap();
    wait(&c, 600, |d| job_line(d) > 30);
    assert!(estop(&c).halted);
    let d = wait(&c, 5, |d| d.job.is_none());
    assert_eq!(d.summary, Summary::Faulted);
    let last = d.last_job.as_ref().unwrap().status.clone();
    assert_eq!(last.state, "failed");
    assert!(
        last.reason.unwrap().contains("emergency stop"),
        "{:?}",
        d.last_job
    );
    assert!(d.heaters.iter().all(|h| h.target == 0.0));
    // Job controls have nothing to act on.
    assert_eq!(c.call(Call::JobResume).unwrap_err().code, ErrorCode::State);
    let events: Vec<(Level, String)> = c
        .take_notifications()
        .into_iter()
        .filter_map(|n| match n {
            Notification::Event(e) => Some((e.level, e.message)),
            _ => None,
        })
        .collect();
    assert!(
        events
            .iter()
            .any(|(l, m)| *l == Level::Warn && m.starts_with("emergency stop requested"))
    );
    assert!(
        events
            .iter()
            .any(|(l, m)| *l == Level::Error && m.starts_with("machine faulted: emergency stop"))
    );
    assert!(
        events
            .iter()
            .any(|(l, m)| *l == Level::Error && m.starts_with("job ring.gcode: failed"))
    );

    // Recover, print again, pause, stop while paused.
    c.call(Call::MachineRecover).unwrap();
    start(&c, "ring.gcode").unwrap();
    wait(&c, 600, |d| job_line(d) > 30);
    c.call(Call::JobPause).unwrap();
    wait(&c, 30, |d| d.summary == Summary::Paused);
    assert!(estop(&c).halted);
    let d = wait(&c, 5, |d| d.job.is_none());
    assert_eq!(d.summary, Summary::Faulted);
    assert_eq!(d.last_job.unwrap().status.state, "failed");
    r.sleep(1000);
}

/// Faulted by an `M112` and latched: `M999` does not clear it, `recover`
/// does.
fn assert_stopped_by_m112(c: &LocalClient) {
    let d = c.state().unwrap();
    assert_eq!(d.summary, Summary::Faulted, "{d:?}");
    assert_eq!(
        machine(&d).reason.as_deref(),
        Some("emergency stop (M112)"),
        "{d:?}"
    );
    assert!(d.heaters.iter().all(|h| h.target == 0.0), "{:?}", d.heaters);
    gcode(c, "M999").unwrap_err();
    assert_eq!(c.state().unwrap().summary, Summary::Faulted);
    c.call(Call::MachineRecover).unwrap();
    assert_eq!(c.state().unwrap().summary, Summary::Idle);
}

/// A typed `M112` is an `estop`: never behind the running line or the
/// queue, whatever runs.
#[test]
fn m112_on_the_console_is_an_estop() {
    let (r, c) = Rig::up(70, &[("ring.gcode", &program(1))]);
    let other = r.client();
    let m112 = |l: &str| {
        let t0 = r.clock.now();
        let v = gcode(&other, l).unwrap();
        let took = r.clock.elapsed(t0);
        assert!(took <= Duration::from_millis(100), "{took:?}");
        assert!(v.machine.starts_with("faulted"), "{v:?}");
        assert!(v.output[0].contains("emergency stop"), "{v:?}");
    };
    // A move runs and a line waits behind it.
    home(&c);
    gcode(&c, "M104 S50").unwrap();
    let run = |l: &str| c.send(Call::GcodeRun(GcodeRunParams { line: l.into() }));
    let (mv, waits) = (run("G1 X200 Y200 F600"), run("M105"));
    r.sleep(2000);
    m112("M 112");
    assert_eq!(answer(&c, mv, 5).unwrap_err().code, ErrorCode::Fault);
    assert_eq!(answer(&c, waits, 5).unwrap_err().code, ErrorCode::Cancelled);
    assert_stopped_by_m112(&c);
    // While a file prints, where other lines go to the job.
    start(&c, "ring.gcode").unwrap();
    wait(&c, 600, |d| job_line(d) > 30);
    m112("N7 m112 ; now");
    let d = wait(&c, 5, |d| d.job.is_none());
    assert_eq!(d.last_job.unwrap().status.state, "failed");
    assert_stopped_by_m112(&c);
    // Again while stopped: another stop, as `estop`.
    m112("M112");
    m112("M112");
    assert_stopped_by_m112(&c);
    // Taken beyond the bound of waiting requests.
    let bound = kiseki_printer::core::INBOX_BOUND;
    let ids: Vec<u64> = (0..bound + 1).map(|_| c.send(Call::StateGet)).collect();
    let stop = run("M112");
    for id in ids {
        let _ = answer(&c, id, 5);
    }
    answer(&c, stop, 5).unwrap();
    assert_stopped_by_m112(&c);
}

/// `M112` in a print file stops when the line is read, with moves before it
/// still queued, and latches; in a batch the same.
#[test]
fn m112_in_a_file_or_a_batch_is_an_estop() {
    let file = "G28\nM104 S50\nG1 X20 Y20 F6000\nG1 X200 Y200 F600\nM112\nG1 X20 Y20\n";
    let (r, c) = Rig::up(71, &[("stop.gcode", file)]);
    c.call(Call::MachineEnable).unwrap();
    start(&c, "stop.gcode").unwrap();
    let d = wait(&c, 600, |d| {
        d.summary == Summary::Faulted && d.job.is_none()
    });
    let last = d.last_job.as_ref().unwrap().status.clone();
    assert_eq!(last.state, "failed");
    assert!(last.reason.as_deref().unwrap().contains("M112"), "{last:?}");
    let at = r.sim.lock().unwrap().as_ref().unwrap().toolhead();
    assert!(at[0] < 190.0, "the queued move did not run out: {at:?}");
    assert_stopped_by_m112(&c);

    home(&c);
    let id = c.send(Call::GcodeBatch(kiseki_api::GcodeBatchParams {
        lines: ["M104 S50", "G1 X200 F600", "M112", "M105"]
            .map(String::from)
            .to_vec(),
        stats: false,
    }));
    let v = answer(&c, id, 60).unwrap();
    assert_eq!(v["failed"]["line"], 3, "{v}");
    assert_stopped_by_m112(&c);
}

/// `estop` before the machine exists is remembered and acted on as soon
/// as bring-up ends.
#[test]
fn estop_during_bring_up_halts_once_the_machine_exists() {
    let r = Rig::new(8, &[]);
    let c = r.client();
    assert_eq!(c.state().unwrap().summary, Summary::Connecting);
    assert_eq!(
        estop(&c),
        EstopResult {
            halted: false,
            pending: true,
            dropped: 0
        }
    );
    let d = wait(&c, 30, |d| d.summary != Summary::Connecting);
    assert_eq!(d.summary, Summary::Faulted);
    assert_eq!(
        machine(&d).reason.as_deref(),
        Some(kiseki_printer::core::ESTOP_REASON)
    );
}

/// A device-latched thermal fault mid-print: the job fails, the daemon is
/// `faulted` and stays so until an explicit recover.
#[test]
fn a_fault_during_a_print_needs_an_explicit_recover() {
    let text = program(2);
    let third = text.lines().count() as u64 / 3;
    let cfg = config();
    let hc = cfg.heaters.iter().find(|h| h.name == "hotend").unwrap();
    let (r, c) = Rig::up(9, &[("ring.gcode", &text)]);
    c.call(Call::Subscribe(TopicsParams {
        topics: vec![Topic::Event],
    }))
    .unwrap();
    follow_everything(&c);
    start(&c, "ring.gcode").unwrap();
    wait(&c, 600, |d| job_line(d) > third);
    let th = r
        .sim
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .device(hc.output.device)
        .thermal();
    th.lock().unwrap().channel_fault[usize::from(hc.sensor.index)] =
        Some(kiseki_sim::ChannelFault::Short);
    let d = wait(&c, 30, |d| d.summary == Summary::Faulted && d.job.is_none());
    let last = d.last_job.as_ref().unwrap();
    assert_eq!(last.status.state, "failed");
    assert!(last.status.reason.is_some());
    assert!(machine(&d).reason.is_some());
    assert!(d.heaters.iter().all(|h| h.target == 0.0));
    r.sleep(300);
    assert!(!th.lock().unwrap().heater_on[usize::from(hc.output.index)]);
    // No automatic recovery, and nothing runs.
    r.sleep(10_000);
    let d = c.state().unwrap();
    assert_eq!(d.summary, Summary::Faulted);
    let e = start(&c, "ring.gcode").unwrap_err();
    assert_eq!(
        (e.code, e.summary),
        (ErrorCode::State, Some(Summary::Faulted))
    );
    // The subscriber saw the fault as an error event and as a summary.
    let notes = c.take_notifications();
    assert!(notes.iter().any(
        |n| matches!(n, Notification::Event(e) if e.level == Level::Error && e.message.starts_with("machine faulted"))
    ));
    assert!(notes.iter().any(|n| matches!(n, Notification::Objects(d)
                if d.changed.get("daemon").and_then(|o| o.get("summary"))
                    == Some(&serde_json::json!("faulted")))));
    // With the sensor still shorted the device faults again at once: a
    // recover cannot hide a standing fault.
    let _ = c.call(Call::MachineRecover);
    r.sleep(2000);
    assert_eq!(c.state().unwrap().summary, Summary::Faulted);
    // Fault removed, explicit recover: idle, the failed job still on record.
    th.lock().unwrap().channel_fault[usize::from(hc.sensor.index)] = None;
    r.sleep(1000);
    c.call(Call::MachineRecover).unwrap();
    let d = c.state().unwrap();
    assert_eq!(d.summary, Summary::Idle, "{:?}", d.machine);
    assert_eq!(d.last_job.unwrap().status.state, "failed");
}

/// Two clients, one subscribed: the subscriber's object model and the
/// other's `state.get` describe the same state; the console is shared;
/// the retired `state` topic is refused like an unknown one.
#[test]
fn two_clients_see_one_consistent_state() {
    let (r, a) = Rig::up(10, &[]);
    let b = r.client();
    assert_ne!(a.id(), b.id());
    let v = a
        .call(Call::Subscribe(TopicsParams {
            topics: vec![Topic::Console, Topic::Event],
        }))
        .unwrap();
    assert_eq!(v["topics"], serde_json::json!(["event", "console"]));
    a.send_text(r#"{"id":99,"method":"subscribe","params":{"topics":["state"]}}"#);
    let e = a.wait(Some(99), Duration::from_secs(1)).unwrap();
    assert_eq!(e.error.map(|e| e.code), Some(ErrorCode::BadRequest));
    // The subscriber starts from the current state and the event log.
    let mut mirror = follow_everything(&a);
    assert_eq!(
        mirror.model().unwrap().state_doc(0.0).summary,
        Summary::Idle
    );
    let first = a.take_notifications();
    let replay: Vec<u64> = first
        .iter()
        .filter_map(|n| match n {
            Notification::Event(e) => Some(e.seq),
            _ => None,
        })
        .collect();
    assert!(
        !replay.is_empty() && replay.windows(2).all(|w| w[1] == w[0] + 1),
        "{replay:?}"
    );

    // B works; both send console lines (one modal state, one order).
    home(&b);
    gcode(&b, "G1 X40 Y40 F6000").unwrap();
    gcode(&a, "G91").unwrap();
    gcode(&b, "G1 X5").unwrap();
    gcode(&a, "G1 Y5").unwrap();
    gcode(&b, "G90").unwrap();
    r.sleep(600);
    let got = b.state().unwrap();
    let p = machine(&got).position;
    assert!(
        (p[0].unwrap() - 45.0).abs() < 0.02 && (p[1].unwrap() - 45.0).abs() < 0.02,
        "{p:?}"
    );
    let notes = a.take_notifications();
    let mut deltas = 0;
    for n in &notes {
        if let Notification::Objects(d) = n {
            deltas += 1;
            mirror.apply(d);
        }
    }
    assert!(deltas > 4, "{deltas} deltas");
    let last_state = mirror.model().unwrap().state_doc(got.t_s);
    // The view carries no diagnostics (diagnostic fields alone send no
    // delta) and the age of the look at that moment.
    let strip = |d: &StateDoc| StateDoc {
        t_s: 0.0,
        machine_age_s: 0.0,
        heaters: Vec::new(),
        diagnostics: None,
        machine: d.machine.clone().map(|m| kiseki_api::MachineState {
            lock_hold_max_s: 0.0,
            ..m
        }),
        ..d.clone()
    };
    assert_eq!(strip(&last_state), strip(&got));
    let console: Vec<(u64, &str)> = notes
        .iter()
        .filter_map(|n| match n {
            Notification::Console(e) => Some((e.client, e.line.as_str())),
            _ => None,
        })
        .collect();
    assert_eq!(
        console,
        [
            (b.id().0, "G1 X40 Y40 F6000"),
            (a.id().0, "G91"),
            (b.id().0, "G1 X5"),
            (a.id().0, "G1 Y5"),
            (b.id().0, "G90"),
        ]
    );
    // B subscribed to nothing and got nothing unasked.
    assert!(b.take_notifications().is_empty());
    // Unsubscribing ends the stream.
    let v = a
        .call(Call::Unsubscribe(TopicsParams {
            topics: vec![Topic::Event],
        }))
        .unwrap();
    assert_eq!(v["topics"], serde_json::json!(["console"]));
    a.call(Call::ObjectsUnsubscribe).unwrap();
    a.take_notifications();
    gcode(&b, "G1 X60").unwrap();
    r.sleep(600);
    let notes = a.take_notifications();
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(matches!(&notes[0], Notification::Console(e) if e.line == "G1 X60"));
}

/// A new `console` subscriber gets the last 200 entries in order (lines
/// and batches of any client), then the live ones.
#[test]
fn a_console_subscriber_gets_the_last_200_entries() {
    let (_r, a) = Rig::up(14, &[]);
    let b = a.handle().client();
    for i in 0..204 {
        gcode(&b, &format!("M118 line {i}")).unwrap();
    }
    b.call(Call::GcodeBatch(kiseki_api::GcodeBatchParams {
        lines: vec!["G90".into(), "G91".into()],
        stats: false,
    }))
    .unwrap();
    a.call(Call::Subscribe(TopicsParams {
        topics: vec![Topic::Console],
    }))
    .unwrap();
    let replay: Vec<(u64, String)> = a
        .take_notifications()
        .into_iter()
        .filter_map(|n| match n {
            Notification::Console(e) => Some((e.seq, e.line)),
            _ => None,
        })
        .collect();
    assert_eq!(replay.len(), kiseki_printer::core::CONSOLE_LOG);
    assert!(
        replay.windows(2).all(|w| w[1].0 == w[0].0 + 1),
        "{replay:?}"
    );
    assert_eq!(replay[0].1, "M118 line 5");
    assert_eq!(replay[198].1, "M118 line 203");
    assert_eq!(replay[199].1, "gcode.batch: 2 lines");
    gcode(&b, "M118 live").unwrap();
    let live = a.take_notifications();
    assert!(
        matches!(&live[..], [Notification::Console(e)] if e.line == "M118 live" && e.seq == replay[199].0 + 1),
        "{live:?}"
    );
}

/// A console log filled with client-sized lines stays bounded: the kept
/// copies are truncated (and marked), and the replay is small, so a new
/// subscriber is never dropped and an `estop` queued behind its subscribe
/// is only delayed by that small, bounded serialisation.
#[test]
fn a_large_console_log_replays_bounded() {
    let (_r, a) = Rig::up(15, &[]);
    let b = a.handle().client();
    let big = format!("M118 {}", "x".repeat(600_000));
    for _ in 0..3 {
        b.call(Call::GcodeRun(GcodeRunParams { line: big.clone() }))
            .unwrap();
    }
    a.call(Call::Subscribe(TopicsParams {
        topics: vec![Topic::Console],
    }))
    .unwrap();
    let out = kiseki_printer::server::Outbox::default();
    let mut total = 0usize;
    let mut last_seq = 0;
    for n in a.take_notifications() {
        if let Notification::Console(e) = &n {
            assert!(
                e.line.len() <= kiseki_printer::core::CONSOLE_LINE_KEPT,
                "kept line {} bytes",
                e.line.len()
            );
            assert!(e.truncated, "a 600 KB line must be marked truncated");
            last_seq = e.seq;
        }
        out.send(&std::sync::Arc::new(
            kiseki_api::ServerMessage::Notification(n.clone()),
        ));
        total += kiseki_api::ServerMessage::Notification(n).to_line().len();
    }
    assert_eq!(last_seq, 3);
    // A new subscriber's outbox stays open and the replay cost is bounded
    // well under the connection's backlog bound.
    assert!(!out.closed(), "a {total} byte replay closed the outbox");
    // The cap counts serialised bytes; `total` is the entries without
    // framing (one byte per entry at most [`CONSOLE_LOG`] of them).
    assert!(
        total <= kiseki_printer::core::CONSOLE_LOG_BYTES + kiseki_printer::core::CONSOLE_LOG,
        "replay of {total} bytes is not bounded"
    );
}

/// Regression (delta review): the kept log cap counts serialised bytes
/// (JSON-escaped), so control characters, quotes and backslashes cannot
/// push a replay over the wire into closing a new subscriber's outbox.
#[test]
fn a_replay_of_escaped_lines_is_bounded() {
    let (_r, a) = Rig::up(18, &[]);
    let b = a.handle().client();
    // A control character costs 6 bytes serialised, a quote or backslash 2.
    let ctl: String = (0..4000).map(|i| ['\u{1}', '"', '\\'][i % 3]).collect();
    for _ in 0..80 {
        b.call(Call::GcodeRun(GcodeRunParams {
            line: format!("M118 {ctl}"),
        }))
        .unwrap();
    }
    a.call(Call::Subscribe(TopicsParams {
        topics: vec![Topic::Console],
    }))
    .unwrap();
    let out = kiseki_printer::server::Outbox::default();
    let mut total = 0usize;
    for n in a.take_notifications() {
        out.send(&std::sync::Arc::new(
            kiseki_api::ServerMessage::Notification(n.clone()),
        ));
        total += kiseki_api::ServerMessage::Notification(n).to_line().len();
    }
    assert!(!out.closed(), "a {total} byte replay closed the outbox");
    assert!(
        total <= kiseki_printer::core::CONSOLE_LOG_BYTES,
        "replay of {total} bytes is not bounded"
    );
}

/// A live console line longer than the per-entry cap is sent to
/// subscribers as a truncated (and marked), bounded copy, so one huge line
/// cannot close every console subscriber; the caller's own response stays
/// whole.
#[test]
fn a_huge_live_console_line_is_bounded_not_the_caller() {
    let (_r, a) = Rig::up(19, &[]);
    let b = a.handle().client();
    a.call(Call::Subscribe(TopicsParams {
        topics: vec![Topic::Console],
    }))
    .unwrap();
    a.take_notifications();
    let big = format!("M118 {}", "x".repeat(100_000));
    let r = b
        .call(Call::GcodeRun(GcodeRunParams { line: big.clone() }))
        .unwrap();
    // The caller's response carries the full (short) output untruncated.
    let OutputResult { output, .. } = serde_json::from_value(r).unwrap();
    assert_eq!(output.len(), 1);
    assert!(output[0].starts_with("note: skipped `M118`"));
    // The other console subscriber gets a bounded copy, marked truncated.
    let out = kiseki_printer::server::Outbox::default();
    let mut truncated = false;
    for n in a.take_notifications() {
        if let Notification::Console(e) = &n {
            assert!(e.truncated, "a 100 KB live line must be marked truncated");
            assert!(e.line.len() < big.len(), "the live line was not cut");
            truncated = true;
        }
        out.send(&std::sync::Arc::new(
            kiseki_api::ServerMessage::Notification(n.clone()),
        ));
    }
    assert!(truncated, "no console notification reached the subscriber");
    assert!(!out.closed(), "the live entry closed the subscriber");
}

#[test]
fn malformed_and_unknown_messages_get_typed_errors() {
    let (r, c) = Rig::up(11, &[]);
    let before = c.state().unwrap();
    let cases: [(&str, Option<u64>, ErrorCode); 9] = [
        ("{nope", None, ErrorCode::BadRequest),
        ("", None, ErrorCode::BadRequest),
        ("[1,2,3]", None, ErrorCode::BadRequest),
        ("\"estop\"", None, ErrorCode::BadRequest),
        (r#"{"method":"estop"}"#, None, ErrorCode::BadRequest),
        (
            r#"{"id":"seven","method":"state.get"}"#,
            None,
            ErrorCode::BadRequest,
        ),
        (
            r#"{"id":21,"method":"warp.engage","params":{}}"#,
            Some(21),
            ErrorCode::UnknownMethod,
        ),
        (
            r#"{"id":22,"method":"gcode.run","params":{"line":17}}"#,
            Some(22),
            ErrorCode::BadRequest,
        ),
        (
            r#"{"id":23,"method":"subscribe","params":{"topics":["weather"]}}"#,
            Some(23),
            ErrorCode::BadRequest,
        ),
    ];
    for (text, id, code) in cases {
        c.send_text(text);
        let resp = c.wait(None, Duration::from_secs(1)).expect(text);
        assert_eq!(resp.id, id, "{text}");
        assert_eq!(resp.result, None);
        assert_eq!(
            resp.error.as_ref().map(|e| e.code),
            Some(code),
            "{text}: {resp:?}"
        );
    }
    // Well-formed text works on the same connection; unknown fields are
    // ignored and params may be absent.
    c.send_text(r#"{"id":30,"method":"state.get","future":true}"#);
    let resp = c.wait(Some(30), Duration::from_secs(1)).unwrap();
    let d: StateDoc = serde_json::from_value(resp.result.unwrap()).unwrap();
    assert_eq!(d.summary, Summary::Idle);
    // Nothing was disturbed: no estop happened, the machine is as before.
    assert_eq!(d.machine, before.machine);
    assert_eq!(d.queue.pending, 0);
    gcode(&c, "M17").unwrap();
    r.sleep(100);
}

/// A client that goes away with a command running: the command runs to
/// its end, its answer is dropped, the daemon and the other clients go on.
#[test]
fn a_client_disconnecting_mid_request_disturbs_nothing() {
    let (r, c) = Rig::up(12, &[]);
    let handle = r.daemon.as_ref().unwrap().handle();
    home(&c);
    gcode(&c, "G1 X20 Y20 F6000").unwrap();
    let gone = r.client();
    gone.call(Call::Subscribe(TopicsParams {
        topics: vec![Topic::Console],
    }))
    .unwrap();
    follow_everything(&gone);
    assert_eq!(handle.clients(), 2);
    gone.send(Call::GcodeRun(GcodeRunParams {
        line: "G1 X120 F3000".into(),
    }));
    // A second request of the same client waits in the queue behind it.
    gone.send(Call::GcodeRun(GcodeRunParams {
        line: "G1 Y60 F3000".into(),
    }));
    r.sleep(500);
    let d = c.state().unwrap();
    assert_eq!(
        (d.queue.running.as_deref(), d.queue.pending),
        (Some("gcode.run"), 1)
    );
    drop(gone);
    assert_eq!(handle.clients(), 1);
    // Reads are served meanwhile; both commands still run in order.
    let d = wait(&c, 60, |d| {
        d.queue.running.is_none() && d.queue.pending == 0
    });
    assert_eq!(d.summary, Summary::Idle);
    let p = machine(&d).position;
    assert!(
        (p[0].unwrap() - 120.0).abs() < 0.02 && (p[1].unwrap() - 60.0).abs() < 0.02,
        "{p:?}"
    );
    gcode(&c, "M114").unwrap();
}

/// The queue is bounded: one more command than it holds is refused
/// `busy`, and every queued one is answered in order.
#[test]
fn a_full_queue_answers_busy() {
    let (r, c) = Rig::up(13, &[]);
    home(&c);
    let ids: Vec<u64> = (0..kiseki_printer::core::QUEUE_BOUND + 3)
        .map(|_| {
            c.send(Call::GcodeRun(GcodeRunParams {
                line: "G4 P20".into(),
            }))
        })
        .collect();
    r.sleep(100);
    let mut busy = 0;
    let mut ok = 0;
    for id in ids {
        match c
            .wait(Some(id), Duration::from_secs(60))
            .unwrap()
            .into_result()
        {
            Ok(_) => ok += 1,
            Err(e) => {
                assert_eq!(e.code, ErrorCode::Busy);
                busy += 1;
            }
        }
    }
    // They all arrive in one intake pass, before the command thread takes
    // the first: the bound is what queues.
    assert_eq!((ok, busy), (kiseki_printer::core::QUEUE_BOUND, 3));
    assert_eq!(c.state().unwrap().summary, Summary::Idle);
}

/// The same seed gives the same event log, timestamps included.
#[test]
fn the_same_seed_gives_the_same_event_log() {
    let run = |seed: u64| {
        let (r, c) = Rig::up(seed, &[("ring.gcode", &program(1))]);
        home(&c);
        gcode(&c, "G1 X30 Y30 F6000").unwrap();
        start(&c, "ring.gcode").unwrap();
        wait(&c, 600, |d| job_line(d) > 40);
        estop(&c);
        wait(&c, 5, |d| d.job.is_none());
        c.call(Call::Subscribe(TopicsParams {
            topics: vec![Topic::Event],
        }))
        .unwrap();
        let log: Vec<String> = c
            .take_notifications()
            .into_iter()
            .filter_map(|n| match n {
                Notification::Event(e) => Some(format!(
                    "{} {:.6} {:?} {}",
                    e.seq, e.t_s, e.level, e.message
                )),
                _ => None,
            })
            .collect();
        r.sleep(10);
        (log, c.hello().unwrap().instance)
    };
    let (a, ia) = run(21);
    let (b, ib) = run(21);
    assert!(a.len() >= 6, "{a:#?}");
    assert_eq!(a, b);
    assert_eq!(ia, ib);
}

// ---- the emergency stop latch (review finding 1) ----

fn toolhead(r: &Rig) -> [f64; 3] {
    r.sim.lock().unwrap().as_ref().unwrap().toolhead()
}

fn answer(c: &LocalClient, id: u64, secs: u64) -> Result<serde_json::Value, ApiError> {
    c.wait(Some(id), Duration::from_secs(secs))
        .unwrap_or_else(|| panic!("request {id} was not answered"))
        .into_result()
}

/// Faulted and staying so: nothing moves, nothing heats, for `ms`.
fn assert_stays_halted(r: &Rig, c: &LocalClient, ms: u64) {
    let at = toolhead(r);
    r.sleep(ms);
    let d = c.state().unwrap();
    assert_eq!(d.summary, Summary::Faulted, "{d:?}");
    assert_eq!(machine(&d).state, "faulted");
    assert!(d.heaters.iter().all(|h| h.target == 0.0), "{:?}", d.heaters);
    assert_eq!(toolhead(r), at, "the toolhead moved after the stop");
}

/// The reviewer's reproduction: after a stop, one client sends recover,
/// enable, home, a move and a stop in one go. The stop used to be answered
/// `halted: false` (decided from the published summary) and everything
/// before it then ran.
#[test]
fn estop_behind_a_recover_and_more_is_never_dropped() {
    let (r, c) = Rig::up(31, &[]);
    home(&c);
    gcode(&c, "G1 X20 Y20 F6000").unwrap();
    assert!(estop(&c).halted);
    assert_eq!(c.state().unwrap().summary, Summary::Faulted);
    let before = toolhead(&r);
    let rec = c.send(Call::MachineRecover);
    let en = c.send(Call::MachineEnable);
    let hm = c.send(Call::MachineHome(HomeParams::default()));
    let mv = c.send(Call::GcodeRun(GcodeRunParams {
        line: "G1 X150 Y150 F3000".into(),
    }));
    let es = c.send(Call::Estop);
    let e: EstopResult = serde_json::from_value(answer(&c, es, 5).unwrap()).unwrap();
    assert!(e.halted && !e.pending, "{e:?}");
    // The recover was requested before this stop: it does not clear it.
    let rec = answer(&c, rec, 20).unwrap_err();
    assert!(
        matches!(rec.code, ErrorCode::Cancelled | ErrorCode::Fault),
        "{rec:?}"
    );
    // Behind the first stop's latch nothing but a recover was taken.
    for id in [en, hm, mv] {
        let e = answer(&c, id, 20).unwrap_err();
        assert_eq!(
            (e.code, e.summary),
            (ErrorCode::State, Some(Summary::Faulted)),
            "{e:?}"
        );
        assert!(e.message.contains("emergency stop is latched"), "{e:?}");
    }
    assert_stays_halted(&r, &c, 5000);
    assert_eq!(toolhead(&r), before);
    // A recover requested after the stop clears it; then all is normal.
    c.call(Call::MachineRecover).unwrap();
    assert_eq!(c.state().unwrap().summary, Summary::Idle);
    home(&c);
    gcode(&c, "G1 X30 Y30 F6000").unwrap();
    let at = toolhead(&r);
    assert!(
        (at[0] - 30.0).abs() < 0.1 && (at[1] - 30.0).abs() < 0.1,
        "{at:?}"
    );
}

/// The same with the recover alone, and with the stop sent first: only
/// the order of the requests decides, at one and the same instant.
#[test]
fn estop_and_recover_in_one_instant_follow_their_order() {
    let (r, c) = Rig::up(32, &[]);
    home(&c);
    assert!(estop(&c).halted);
    // recover, then stop: halted.
    let rec = c.send(Call::MachineRecover);
    let e = estop(&c);
    assert!(e.halted, "{e:?}");
    assert!(answer(&c, rec, 20).is_err());
    assert_stays_halted(&r, &c, 2000);
    // stop, then recover: the recover was requested after it and clears it.
    let es = c.send(Call::Estop);
    let rec = c.send(Call::MachineRecover);
    assert!(answer(&c, es, 5).is_ok());
    answer(&c, rec, 20).unwrap();
    r.sleep(1000);
    let d = c.state().unwrap();
    assert_eq!(d.summary, Summary::Idle);
    // Not re-energised by the recover: heater targets stay 0.
    assert!(d.heaters.iter().all(|h| h.target == 0.0));
}

/// A stop sent at several instants after a recover was requested: before
/// the command thread took it, while it runs, after it finished. Whatever
/// the instant, the machine ends halted, and a later recover brings it
/// back.
#[test]
fn estop_racing_a_recover_always_ends_halted() {
    let (r, c) = Rig::up(36, &[]);
    let other = r.client();
    home(&c);
    assert!(estop(&c).halted);
    let mut outcomes = std::collections::BTreeMap::<String, u32>::new();
    for us in [
        0u64, 20, 50, 100, 150, 200, 300, 400, 500, 700, 1000, 1500, 2000, 3000, 5000, 10_000,
        50_000, 500_000,
    ] {
        let rec = c.send(Call::MachineRecover);
        r.clock.sleep(Duration::from_micros(us));
        let e = estop(&other);
        assert!(e.halted, "{us} us: {e:?}");
        let a = answer(&c, rec, 20);
        let kind = match &a {
            Ok(_) => "recovered, then halted".to_string(),
            Err(e) if e.code == ErrorCode::Cancelled => "cancelled in the queue".into(),
            Err(e) if e.message.contains("overtaken") => "overtaken while running".into(),
            Err(e) if e.message.contains("recover refused") => "refused at the gate".into(),
            // The halt's abort flag ended the recover's own alignment move.
            Err(e) if e.code == ErrorCode::Fault && e.message.contains("aborted") => {
                "aborted while running".into()
            }
            // The recover saw the pending halt between its device requests
            // and ended there (docs/host-architecture.md "Halt and exit
            // paths").
            Err(e) if e.code == ErrorCode::Fault && e.message.contains("emergency stop (api)") => {
                "ended by the pending stop".into()
            }
            Err(e) => panic!("{us} us: {e:?}"),
        };
        println!("stop {us} us after the recover request: {kind}");
        *outcomes.entry(kind).or_default() += 1;
        assert_stays_halted(&r, &c, 700);
        // Nothing else is taken meanwhile.
        let e = c.call(Call::MachineEnable).unwrap_err();
        assert_eq!(e.code, ErrorCode::State, "{us} us");
        c.call(Call::MachineRecover).unwrap();
        assert_eq!(c.state().unwrap().summary, Summary::Idle, "{us} us");
        // Back to faulted for the next round.
        assert!(estop(&c).halted);
    }
    println!("{outcomes:?}");
    // The instants cover a recover that finished first and one that did not.
    assert!(
        outcomes.contains_key("recovered, then halted"),
        "{outcomes:?}"
    );
    assert!(outcomes.len() >= 2, "{outcomes:?}");
}

/// A stop with commands waiting: each is answered `cancelled`, none runs,
/// a queued `job.start` leaves nothing behind.
#[test]
fn estop_cancels_everything_queued() {
    let (r, c) = Rig::up(37, &[("ring.gcode", &program(1))]);
    let other = r.client();
    home(&c);
    gcode(&c, "G1 X20 Y20 F6000").unwrap();
    let running = c.send(Call::GcodeRun(GcodeRunParams {
        line: "G1 X200 Y200 F1200".into(),
    }));
    r.sleep(500);
    let mut queued: Vec<u64> = (0..4)
        .map(|i| {
            c.send(Call::GcodeRun(GcodeRunParams {
                line: format!("G1 X{} Y50 F6000", 50 + 10 * i),
            }))
        })
        .collect();
    queued.push(c.send(Call::MachineDisable));
    queued.push(c.send(Call::JobStart(JobStartParams {
        file: "ring.gcode".into(),
        run: None,
    })));
    r.sleep(100);
    let d = other.state().unwrap();
    assert_eq!(
        (d.queue.running.as_deref(), d.queue.pending),
        (Some("gcode.run"), 6)
    );
    // The document and the refusals agree from the moment the start waits.
    assert_eq!(d.summary, Summary::Printing);
    let e = estop(&other);
    assert_eq!(
        e,
        EstopResult {
            halted: true,
            pending: false,
            dropped: 6
        }
    );
    for id in queued {
        let e = answer(&c, id, 5).unwrap_err();
        assert_eq!(e.code, ErrorCode::Cancelled, "{e:?}");
        assert!(e.message.contains("emergency stop"), "{e:?}");
    }
    assert_eq!(answer(&c, running, 5).unwrap_err().code, ErrorCode::Fault);
    let d = other.state().unwrap();
    assert_eq!((d.summary, d.queue.pending), (Summary::Faulted, 0));
    assert_eq!(d.job, None);
    assert_stays_halted(&r, &c, 3000);
    // Each request was answered once.
    assert!(!c.answered(running));
    // After a recover the console is free again (no start left pending).
    c.call(Call::MachineRecover).unwrap();
    gcode(&c, "M114").unwrap();
    assert_eq!(c.state().unwrap().summary, Summary::Idle);
}

/// While the latch is set no recover gets through the machine: a job file
/// that keeps sending `M999` cannot undo a stop.
#[test]
fn a_recover_inside_a_job_cannot_undo_an_estop() {
    let text = "M999\n".repeat(200_000);
    let (r, c) = Rig::up(38, &[("recover.gcode", &text)]);
    home(&c);
    start(&c, "recover.gcode").unwrap();
    wait(&c, 60, |d| job_line(d) > 50);
    assert!(estop(&c).halted);
    let d = wait(&c, 5, |d| d.job.is_none());
    assert_eq!(d.summary, Summary::Faulted);
    let last = d.last_job.unwrap().status;
    assert_eq!(last.state, "failed");
    assert!(last.read_line < 190_000, "the job ran on: {last:?}");
    // It was the machine's recover gate that stopped it.
    assert!(
        last.reason.as_deref().unwrap().contains("recover refused"),
        "{last:?}"
    );
    assert_stays_halted(&r, &c, 2000);
    // The console's M999 is refused like any command but machine.recover.
    let e = gcode(&c, "M999").unwrap_err();
    assert_eq!(
        (e.code, e.summary),
        (ErrorCode::State, Some(Summary::Faulted))
    );
    assert_stays_halted(&r, &c, 500);
    c.call(Call::MachineRecover).unwrap();
    assert_eq!(c.state().unwrap().summary, Summary::Idle);
    // Without a latch the console's M999 is an ordinary command.
    gcode(&c, "M999").unwrap();
}

/// The 100 ms target (simulator) also holds while the command thread is in
/// homing, a heat wait or the driver settle time of an enable.
#[test]
fn estop_under_long_operations_stays_within_the_bound() {
    let (r, c) = Rig::up(33, &[]);
    let other = r.client();
    let stop = |what: &str, call: Call, lead_ms: u64, running: &str| {
        let id = c.send(call);
        r.sleep(lead_ms);
        assert_eq!(
            other.state().unwrap().queue.running.as_deref(),
            Some(running),
            "{what}"
        );
        let t0 = r.clock.now();
        let e = estop(&other);
        let took = r.clock.elapsed(t0);
        println!(
            "estop during {what}: {:.3} ms of virtual time",
            took.as_secs_f64() * 1e3
        );
        assert!(e.halted, "{what}: {e:?}");
        assert!(took <= Duration::from_millis(100), "{what}: {took:?}");
        let a = answer(&c, id, 10);
        assert!(a.is_err(), "{what}: {a:?}");
        assert_stays_halted(&r, &c, 500);
        c.call(Call::MachineRecover).unwrap();
        let _ = c.call(Call::MachineDisable);
    };
    // The settle time of the enable (130 ms): stopped 50 ms into it.
    stop("machine.enable", Call::MachineEnable, 50, "machine.enable");
    c.call(Call::MachineEnable).unwrap();
    stop(
        "machine.home",
        Call::MachineHome(HomeParams::default()),
        700,
        "machine.home",
    );
    c.call(Call::MachineEnable).unwrap();
    stop(
        "a heat wait",
        Call::GcodeRun(GcodeRunParams {
            line: "M109 S150".into(),
        }),
        2000,
        "gcode.run",
    );
}

// ---- the published state (review findings 2, 10) ----

/// The state document keeps advancing while the command thread holds the
/// machine lock (a homing approach), shows the command that runs, and
/// says how old its machine part is.
#[test]
fn the_state_document_advances_during_homing_and_moves() {
    let (r, c) = Rig::up(39, &[]);
    let other = r.client();
    c.call(Call::MachineEnable).unwrap();
    let watch = |call: Call, running: &str, ms: u64| {
        let id = c.send(call);
        let (mut max_age, mut max_machine_age) = (0.0f64, 0.0f64);
        let t0 = r.clock.now();
        let base = other.state().unwrap().t_s;
        for i in 0..(ms / 50) {
            r.sleep(50);
            let d = other.state().unwrap();
            let now = base + r.clock.elapsed(t0).as_secs_f64();
            max_age = max_age.max(now - d.t_s);
            max_machine_age = max_machine_age.max(d.machine_age_s);
            assert_eq!(d.queue.running.as_deref(), Some(running), "poll {i}");
        }
        println!(
            "{running}: document at most {max_age:.3} s old, its machine part {max_machine_age:.3} s"
        );
        // The publisher's period plus the poll's own step.
        assert!(max_age <= 0.31, "{running}: {max_age}");
        (id, max_machine_age)
    };
    let (id, _) = watch(
        Call::MachineHome(HomeParams::default()),
        "machine.home",
        1500,
    );
    answer(&c, id, 120).unwrap();
    let d = c.state().unwrap();
    assert_eq!(
        (d.queue.running.clone(), d.machine_age_s < 0.3),
        (None, true)
    );
    assert_eq!(machine(&d).homed, [true; 3]);
    // A long move does not hold the machine lock: the machine part stays
    // fresh.
    let (id, machine_age) = watch(
        Call::GcodeRun(GcodeRunParams {
            line: "G1 X200 Y200 F1500".into(),
        }),
        "gcode.run",
        3000,
    );
    assert!(machine_age <= 0.31, "{machine_age}");
    answer(&c, id, 120).unwrap();
}

// ---- job control (review finding 11), shutdown (finding 4) ----

#[test]
fn job_control_answers_follow_the_requests() {
    let text = program(1);
    let (r, c) = Rig::up(35, &[("ring.gcode", &text)]);
    home(&c);
    start(&c, "ring.gcode").unwrap();
    wait(&c, 600, |d| job_line(d) > 30);
    // Pause, then resume at once (the runner has not shown `pausing` yet):
    // the resume is taken and the job goes on.
    c.call(Call::JobPause).unwrap();
    let e = c.call(Call::JobPause).unwrap_err();
    assert!(e.message.contains("pausing"), "{e:?}");
    c.call(Call::JobResume).unwrap();
    let e = c.call(Call::JobResume).unwrap_err();
    assert!(e.message.contains("not paused"), "{e:?}");
    let line = job_line(&c.state().unwrap());
    r.sleep(3000);
    let d = c.state().unwrap();
    assert_eq!(d.summary, Summary::Printing);
    assert!(job_line(&d) > line, "the job did not go on");
    // Pause for real, cancel, then nothing but a cancel is taken.
    c.call(Call::JobPause).unwrap();
    wait(&c, 30, |d| d.summary == Summary::Paused);
    c.call(Call::JobCancel).unwrap();
    for call in [Call::JobResume, Call::JobPause] {
        let e = c.call(call).unwrap_err();
        assert_eq!(e.code, ErrorCode::State);
        assert!(e.message.contains("cancelling"), "{e:?}");
    }
    c.call(Call::JobCancel).unwrap();
    let d = wait(&c, 30, |d| d.job.is_none());
    assert_eq!(d.last_job.unwrap().status.state, "cancelled");
    assert_eq!(c.call(Call::JobCancel).unwrap_err().code, ErrorCode::State);
    // A new job starts with a clean slate.
    start(&c, "ring.gcode").unwrap();
    c.call(Call::JobPause).unwrap();
    wait(&c, 60, |d| d.summary == Summary::Paused);
    c.call(Call::JobResume).unwrap();
    wait(&c, 30, |d| d.summary == Summary::Printing);
    c.call(Call::JobCancel).unwrap();
    wait(&c, 30, |d| d.job.is_none());
}

/// A shutdown while `job.start` is enabling the motors or opening its
/// file, at several instants: it always ends and the job does not run on
/// (promptly in the start phase; once the job runs, a shutdown is a job
/// cancel, which lets the operation under way finish).
#[test]
fn shutdown_during_a_job_start_ends_promptly() {
    let text = program(1);
    for (seed, ms) in [(40, 0), (41, 15), (42, 120), (43, 140), (44, 400)] {
        let (mut r, c) = Rig::up(seed, &[("ring.gcode", &text)]);
        let _id = c.send(Call::JobStart(JobStartParams {
            file: "ring.gcode".into(),
            run: None,
        }));
        r.sleep(ms);
        let t0 = r.clock.now();
        drop(c);
        r.daemon.take().unwrap().shutdown();
        let took = r.clock.elapsed(t0);
        println!(
            "shutdown {ms} ms into job.start: {:.3} s",
            took.as_secs_f64()
        );
        // Cancel, then after 1 s a halt (a job in its homing does not
        // cancel quickly): bounded either way.
        assert!(took < Duration::from_millis(1500), "{ms} ms: {took:?}");
        assert!(r.sim.lock().unwrap().is_none());
    }
    // A daemon dropped without `shutdown` ends the same way.
    let (mut r, c) = Rig::up(45, &[]);
    c.call(Call::MachineEnable).unwrap();
    drop(c);
    drop(r.daemon.take());
    assert!(
        r.sim.lock().unwrap().is_none(),
        "the simulator was not stopped"
    );
}

/// One client cannot fill the inbox; a stop is taken whatever waits.
#[test]
fn the_inbox_is_bounded_per_client_and_never_refuses_an_estop() {
    let (r, c) = Rig::up(46, &[]);
    let other = r.client();
    c.call(Call::MachineEnable).unwrap();
    let bound = kiseki_printer::core::INBOX_BOUND;
    // All sent in one instant: the intake has not run in between.
    let ids: Vec<u64> = (0..bound + 5).map(|_| c.send(Call::StateGet)).collect();
    let es = c.send(Call::Estop);
    let fine = other.send(Call::StateGet);
    let mut busy = 0;
    for id in ids {
        if let Err(e) = answer(&c, id, 5) {
            assert_eq!(e.code, ErrorCode::Busy, "{e:?}");
            busy += 1;
        }
    }
    assert_eq!(busy, 5);
    let e: EstopResult = serde_json::from_value(answer(&c, es, 5).unwrap()).unwrap();
    assert!(e.halted);
    answer(&other, fine, 5).unwrap();
    assert_stays_halted(&r, &c, 200);
}

// ---- the stop between request and answer (delta review, findings 1, 5) ----

/// What happened between a stop's request and its answer.
#[derive(Debug)]
struct Watched {
    /// Request to answer, virtual time.
    took: Duration,
    /// Toolhead path length meanwhile, mm.
    path: f64,
    /// Latest instant (after the request) a driver was seen going from
    /// off to on.
    enabled_at: Option<Duration>,
    /// Latest instant (after the request) a heater output was seen going
    /// from off to on.
    heated_at: Option<Duration>,
}

fn steps(r: &Rig) -> Vec<i64> {
    r.sim.lock().unwrap().as_ref().unwrap().motor_steps()
}

fn drivers(r: &Rig) -> Vec<bool> {
    r.sim
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .device(0)
        .outputs()
        .enabled
        .to_vec()
}

fn heaters_on(r: &Rig) -> Vec<bool> {
    let g = r.sim.lock().unwrap();
    let th = g.as_ref().unwrap().device(0).thermal();
    th.lock().unwrap().heater_on.to_vec()
}

/// Send a stop from `other` without waiting and sample the simulator every
/// 250 us until it is answered; then check that nothing steps for 300 ms.
fn watched_estop(r: &Rig, other: &LocalClient) -> Watched {
    let t0 = r.clock.now();
    let (en0, ht0) = (drivers(r), heaters_on(r));
    let id = other.send(Call::Estop);
    let mut last = toolhead(r);
    let mut w = Watched {
        took: Duration::ZERO,
        path: 0.0,
        enabled_at: None,
        heated_at: None,
    };
    let (mut en, mut ht) = (en0, ht0);
    let mut n = 0;
    while !other.answered(id) {
        r.clock.sleep(Duration::from_micros(250));
        let p = toolhead(r);
        w.path += (0..3).map(|i| (p[i] - last[i]).powi(2)).sum::<f64>().sqrt();
        last = p;
        let at = r.clock.elapsed(t0);
        let (en1, ht1) = (drivers(r), heaters_on(r));
        if en1.iter().zip(&en).any(|(now, was)| *now && !was) {
            w.enabled_at = Some(at);
        }
        if ht1.iter().zip(&ht).any(|(now, was)| *now && !was) {
            w.heated_at = Some(at);
        }
        (en, ht) = (en1, ht1);
        n += 1;
        assert!(n < 40_000, "the stop was not answered within 10 s");
    }
    w.took = r.clock.elapsed(t0);
    let e: EstopResult = serde_json::from_value(answer(other, id, 1).unwrap()).unwrap();
    assert!(e.halted, "{e:?}");
    let s = steps(r);
    r.sleep(300);
    assert_eq!(steps(r), s, "a motor stepped after the stop was answered");
    assert!(
        heaters_on(r).iter().all(|on| !on),
        "a heater on after the stop"
    );
    w
}

/// The stop target on the simulator, request to answer.
const STOP_TARGET: Duration = Duration::from_millis(100);
/// Fastest toolhead speed of the Ender 3 example (max-velocity 200 mm/s).
const V_MAX: f64 = 200.0;

/// One device round trip of the simulated links, with margin: a request
/// already sent when the stop was requested may still take effect.
const IN_FLIGHT: Duration = Duration::from_millis(1);

/// (a) answered within the target, (b) the toolhead travelled no more
/// than the fastest speed allows in that time (the device stops at once
/// on the halt; only the time until the holder of the machine lock sees
/// the abort flag counts), (c) no driver energised and no heater switched
/// on after the request, except by a request already in flight then
/// (seen within [`IN_FLIGHT`]).
fn assert_prompt(what: &str, w: &Watched) {
    assert!(w.took <= STOP_TARGET, "{what}: answered after {w:?}");
    assert!(
        w.path <= V_MAX * w.took.as_secs_f64() + 0.05,
        "{what}: travelled {w:?}"
    );
    assert!(
        w.enabled_at.is_none_or(|t| t <= IN_FLIGHT),
        "{what}: a driver energised after the stop: {w:?}"
    );
    assert!(
        w.heated_at.is_none_or(|t| t <= IN_FLIGHT),
        "{what}: a heater switched on after the stop: {w:?}"
    );
}

/// Regression for the delta review's blocker (its reproduction
/// `rv2_estop_starved_between_job_lines`): a job of six `G28 X`, the stop
/// swept across the end of the second homing at 1 ms (where it used to
/// wait 7.2 s while the four remaining homings ran).
#[test]
fn estop_across_job_line_boundaries_is_prompt() {
    let text = "G28 X\n".repeat(6);
    let (r, c) = Rig::up(107, &[("h.gcode", &text)]);
    let other = r.client();
    c.call(Call::MachineEnable).unwrap();
    gcode(&c, "G28 X").unwrap();
    let mut worst = Duration::ZERO;
    for k in 0..19u64 {
        let us = 3_566_000 + 1_000 * k;
        start(&c, "h.gcode").unwrap();
        r.clock.sleep(Duration::from_micros(us));
        let w = watched_estop(&r, &other);
        worst = worst.max(w.took);
        assert_prompt(&format!("at {us} us"), &w);
        let d = wait(&c, 60, |d| d.job.is_none());
        assert_eq!(d.summary, Summary::Faulted);
        assert_eq!(machine(&d).reason.as_deref(), Some("emergency stop (api)"));
        c.call(Call::MachineRecover).unwrap();
        c.call(Call::MachineEnable).unwrap();
        gcode(&c, "G28 X").unwrap();
    }
    println!("worst stop across the job line boundary: {worst:?}");
}

/// Regression for the review's second reproduction
/// (`rv2_estop_between_home_and_mesh`): a print start `G28`,
/// `BED_MESH_CALIBRATE`; the stop swept across the end of the homing (the
/// whole mesh used to run, 27.7 s, before the stop was acted on).
#[test]
fn estop_between_homing_and_bed_mesh_is_prompt() {
    let (r, c) = Rig::up(
        111,
        &[("b.gcode", "G28\nBED_MESH_CALIBRATE\nG1 X50 Y50 F3000\n")],
    );
    let other = r.client();
    c.call(Call::MachineEnable).unwrap();
    // The instant reproduced by the review: 10.981 s into the job.
    for k in 0..7u64 {
        let us = 10_975_000 + 1_500 * k;
        c.call(Call::MachineHome(HomeParams::default())).unwrap();
        gcode(&c, "G1 X100 Y100 Z10 F6000").unwrap();
        start(&c, "b.gcode").unwrap();
        r.clock.sleep(Duration::from_micros(us));
        let w = watched_estop(&r, &other);
        assert_prompt(&format!("at {us} us"), &w);
        wait(&c, 60, |d| d.job.is_none());
        c.call(Call::MachineRecover).unwrap();
        c.call(Call::MachineEnable).unwrap();
    }
}

/// The stop at chosen instants through every operation kind: enable,
/// homing, a long move, a heat wait, a bed mesh, a recover. Instants are
/// dense near each operation's start (where the abort flag used to be
/// cleared) and spread over the rest.
#[test]
fn estop_through_every_operation_kind_is_prompt() {
    let (r, c) = Rig::up(120, &[]);
    let other = r.client();
    let ms = [0u64, 1, 3, 10, 25, 60, 120, 400, 1500];
    let mut worst: Vec<(String, Duration)> = Vec::new();
    let mut run = |what: &str, call: &dyn Fn() -> Call, prep: &dyn Fn(), max_ms: u64| {
        let mut w_max = Duration::ZERO;
        for &at in ms.iter().filter(|&&a| a <= max_ms) {
            prep();
            let id = c.send(call());
            r.sleep(at);
            let w = watched_estop(&r, &other);
            assert_prompt(&format!("{what} at {at} ms"), &w);
            w_max = w_max.max(w.took);
            let _ = answer(&c, id, 60);
            c.call(Call::MachineRecover).unwrap();
        }
        worst.push((what.to_string(), w_max));
    };
    let disabled = || {
        let _ = c.call(Call::MachineDisable);
    };
    let ready = || {
        let _ = c.call(Call::MachineEnable);
    };
    let homed = || {
        let _ = c.call(Call::MachineEnable);
        c.call(Call::MachineHome(HomeParams::default())).unwrap();
        gcode(&c, "G1 X20 Y20 Z10 F6000").unwrap();
    };
    run("enable", &|| Call::MachineEnable, &disabled, 120);
    run(
        "home",
        &|| Call::MachineHome(HomeParams::default()),
        &ready,
        1500,
    );
    let g = |l: &str| {
        let l = l.to_string();
        move || Call::GcodeRun(GcodeRunParams { line: l.clone() })
    };
    run("move", &g("G1 X200 Y200 F3000"), &homed, 1500);
    run("heat wait", &g("M109 S150"), &ready, 1500);
    run("bed mesh", &g("BED_MESH_CALIBRATE"), &homed, 1500);
    let faulted = || {
        let _ = c.call(Call::MachineEnable);
        let _ = estop(&c);
    };
    run("recover", &|| Call::MachineRecover, &faulted, 120);
    println!("worst stop per operation: {worst:?}");
}

/// Shutdown during a console dwell (an abort does not end a dwell): the
/// machine is halted after 1 s of cancel/abort, so shutdown is bounded.
#[test]
fn shutdown_during_a_console_dwell_is_bounded() {
    let (mut r, c) = Rig::up(46, &[]);
    home(&c);
    let _id = c.send(Call::GcodeRun(GcodeRunParams {
        line: "G4 S30".into(),
    }));
    r.sleep(700);
    let t0 = r.clock.now();
    drop(c);
    r.daemon.take().unwrap().shutdown();
    let took = r.clock.elapsed(t0);
    assert!(took < Duration::from_millis(1500), "{took:?}");
    assert!(r.sim.lock().unwrap().is_none());
}

/// SIGUSR1 (user request 2026-11-30): `DaemonHandle::estop_from_signal`,
/// the entry point the daemon's signal thread calls, is exactly an API
/// `estop`: everything queued is cancelled, the machine halts within the
/// bound, the latch holds until a recover requested afterwards; repeated
/// signals are harmless and the daemon keeps serving.
#[test]
fn a_signal_estop_is_an_api_estop() {
    let (r, c) = Rig::up(41, &[]);
    c.call(Call::Subscribe(TopicsParams {
        topics: vec![Topic::Event],
    }))
    .unwrap();
    home(&c);
    let running = c.send(Call::GcodeRun(GcodeRunParams {
        line: "G1 X200 Y200 F1200".into(),
    }));
    r.sleep(500);
    let queued: Vec<u64> = (0..3)
        .map(|i| {
            c.send(Call::GcodeRun(GcodeRunParams {
                line: format!("G1 X{} Y50 F6000", 50 + 10 * i),
            }))
        })
        .collect();
    r.sleep(100);
    let h = r.daemon.as_ref().unwrap().handle();
    let t = r.clock.now();
    for _ in 0..5 {
        h.estop_from_signal();
    }
    for id in queued {
        let e = answer(&c, id, 5).unwrap_err();
        assert_eq!(e.code, ErrorCode::Cancelled, "{e:?}");
    }
    assert_eq!(answer(&c, running, 5).unwrap_err().code, ErrorCode::Fault);
    let d = wait(&c, 1, |d| d.summary == Summary::Faulted);
    assert!(
        r.clock.elapsed(t) <= Duration::from_millis(200),
        "{:?}",
        r.clock.elapsed(t)
    );
    assert_eq!(
        machine(&d).reason.as_deref(),
        Some(kiseki_printer::core::ESTOP_SIGNAL_REASON)
    );
    assert_stays_halted(&r, &c, 1000);
    // More signals while stopped: harmless, still one consistent state.
    h.estop_from_signal();
    h.estop_from_signal();
    r.sleep(200);
    // Latched: nothing but a recover queues.
    let e = gcode(&c, "M114").unwrap_err();
    assert!(e.message.contains("latched"), "{e:?}");
    let events: Vec<String> = c
        .take_notifications()
        .into_iter()
        .filter_map(|n| match n {
            Notification::Event(e) => Some(e.message),
            _ => None,
        })
        .collect();
    assert!(
        events
            .iter()
            .any(|m| m.starts_with("emergency stop requested by signal SIGUSR1")),
        "{events:?}"
    );
    c.call(Call::MachineRecover).unwrap();
    gcode(&c, "M114").unwrap();
    assert_eq!(c.state().unwrap().summary, Summary::Idle);
}

/// A signal stop during bring-up is remembered and applied once the
/// machine exists, as an API `estop` is.
#[test]
fn a_signal_estop_during_bring_up_halts_once_the_machine_exists() {
    let r = Rig::new(42, &[]);
    let c = r.client();
    assert_eq!(c.state().unwrap().summary, Summary::Connecting);
    r.daemon.as_ref().unwrap().handle().estop_from_signal();
    let d = wait(&c, 30, |d| d.summary != Summary::Connecting);
    assert_eq!(d.summary, Summary::Faulted, "{d:?}");
    let e = gcode(&c, "M114").unwrap_err();
    assert!(e.message.contains("latched"), "{e:?}");
    c.call(Call::MachineRecover).unwrap();
    assert_eq!(c.state().unwrap().summary, Summary::Idle);
}

/// Section 16: console lines during a print. A fan change shows in the
/// state at once (well inside the motion queued ahead), the answer goes to
/// the client that sent it and to `console` subscribers, refused lines are
/// `refused`, and the job ends `done`.
#[test]
fn console_lines_during_a_print() {
    let text = program(2);
    let half = text.lines().count() as u64 / 2;
    let (r, c) = Rig::up(31, &[("ring.gcode", &text)]);
    let other = r.client();
    other
        .call(Call::Subscribe(kiseki_api::TopicsParams {
            topics: vec![kiseki_api::Topic::Console],
        }))
        .unwrap();
    start(&c, "ring.gcode").unwrap();
    wait(&c, 600, |d| job_line(d) > half);
    let t0 = r.clock.now();
    let o = gcode(&c, "M106 S51").unwrap();
    assert!(
        r.clock.elapsed(t0) < Duration::from_millis(300),
        "{:?}",
        r.clock.elapsed(t0)
    );
    assert!(o.output.is_empty(), "{o:?}");
    let d = c.state().unwrap();
    assert_eq!(d.summary, Summary::Printing);
    let part = d.fans.iter().find(|f| f.name == "part").unwrap();
    assert!((part.duty - 0.2).abs() < 1e-3, "{part:?}");
    for line in ["G28", "M84", "G91", "M109 S200"] {
        let e = gcode(&c, line).unwrap_err();
        assert_eq!(e.code, ErrorCode::Refused, "{line}: {e}");
    }
    // The other client saw every line on the console topic.
    let mut seen = Vec::new();
    while let Some(n) = other.next_notification(Duration::from_millis(500)) {
        if let Notification::Console(e) = n {
            seen.push((e.line, e.client, e.error.is_some()));
        }
    }
    assert_eq!(seen.len(), 5, "{seen:?}");
    assert_eq!(seen[0], ("M106 S51".into(), c.id().0, false));
    assert!(seen[1..].iter().all(|s| s.2));
    let d = wait(&c, 900, |d| d.job.is_none());
    assert_eq!(d.last_job.unwrap().status.state, "done");
}

/// Section 16 (user decision 2026-12-03): `SET_FAN_SPEED` is on the allow-list
/// during a print, applied at once as `M106`; an unknown fan is refused.
#[test]
fn set_fan_during_a_print() {
    let text = program(2);
    let half = text.lines().count() as u64 / 2;
    let (r, c) = Rig::up(33, &[("ring.gcode", &text)]);
    start(&c, "ring.gcode").unwrap();
    wait(&c, 600, |d| job_line(d) > half);
    let t0 = r.clock.now();
    gcode(&c, "SET_FAN_SPEED FAN=part SPEED=0.5").unwrap();
    assert!(r.clock.elapsed(t0) < Duration::from_millis(300));
    let d = c.state().unwrap();
    assert_eq!(d.summary, Summary::Printing);
    let part = d.fans.iter().find(|f| f.name == "part").unwrap();
    assert!((part.duty - 0.5).abs() < 1e-3, "{part:?}");
    let e = gcode(&c, "SET_FAN_SPEED FAN=nope SPEED=0.5").unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e}");
    c.call(Call::JobCancel).unwrap();
}

/// Console lines sent together with an emergency stop or a queue.clear
/// are each answered (run, or `cancelled`), never lost; the stop halts.
#[test]
fn estop_and_queue_clear_with_console_lines_pending() {
    let text = program(2);
    let half = text.lines().count() as u64 / 2;
    let (r, c) = Rig::up(32, &[("ring.gcode", &text)]);
    start(&c, "ring.gcode").unwrap();
    wait(&c, 600, |d| job_line(d) > half);
    let line = |l: &str| Call::GcodeRun(GcodeRunParams { line: l.into() });
    let ids: Vec<u64> = (0..8).map(|_| c.send(line("M105"))).collect();
    let clear = c.send(Call::QueueClear);
    for id in ids {
        let resp = c.wait(Some(id), Duration::from_secs(5)).expect("answered");
        match resp.into_result() {
            Ok(_) => {}
            Err(e) => assert_eq!(e.code, ErrorCode::Cancelled, "{e}"),
        }
    }
    c.wait(Some(clear), Duration::from_secs(5))
        .unwrap()
        .into_result()
        .unwrap();
    let ids: Vec<u64> = (0..8).map(|_| c.send(line("M106 S255"))).collect();
    let stop = c.send(Call::Estop);
    for id in ids {
        let resp = c.wait(Some(id), Duration::from_secs(5)).expect("answered");
        if let Err(e) = resp.into_result() {
            assert!(
                matches!(
                    e.code,
                    ErrorCode::Cancelled | ErrorCode::Fault | ErrorCode::State
                ),
                "{e}"
            );
        }
    }
    c.wait(Some(stop), Duration::from_secs(5))
        .unwrap()
        .into_result()
        .unwrap();
    let d = wait(&c, 30, |d| d.job.is_none());
    assert_eq!(d.summary, Summary::Faulted);
    assert!(d.heaters.iter().all(|h| h.target == 0.0), "{:?}", d.heaters);
    // Refused while latched.
    let e = gcode(&c, "M105").unwrap_err();
    assert_eq!(e.code, ErrorCode::State, "{e}");
    drop(r);
}

/// A daemon shutdown during a print with console lines waiting (the
/// shutdown order of the 3a fix round: the job is cancelled, the machine
/// closed, then the threads joined): every line gets exactly one answer,
/// none after the daemon is gone, and the answers are the job's own
/// (run before the cancel, or `cancelled`) or a refusal of the closing
/// daemon.
#[test]
fn shutdown_with_console_lines_waiting_answers_each_once() {
    let text = program(2);
    let half = text.lines().count() as u64 / 2;
    let (mut r, c) = Rig::up(47, &[("ring.gcode", &text)]);
    start(&c, "ring.gcode").unwrap();
    wait(&c, 600, |d| job_line(d) > half);
    let line = |l: &str| Call::GcodeRun(GcodeRunParams { line: l.into() });
    let ids: Vec<u64> = ["M104 S210", "M106 S128", "M105", "M114", "M140 S65"]
        .iter()
        .map(|l| c.send(line(l)))
        .collect();
    r.daemon.take().unwrap().shutdown();
    assert!(
        r.sim.lock().unwrap().is_none(),
        "the simulator was not stopped"
    );
    for id in &ids {
        let resp = c
            .wait(Some(*id), Duration::from_millis(1))
            .unwrap_or_else(|| panic!("line {id} never answered"));
        if let Err(e) = resp.into_result() {
            assert!(
                matches!(
                    e.code,
                    ErrorCode::Cancelled | ErrorCode::Fault | ErrorCode::State | ErrorCode::Refused
                ),
                "{e}"
            );
        }
        assert!(!c.answered(*id), "line {id} answered twice");
    }
}

/// Thermal warnings that are not faults reach clients (slice 6 gap round):
/// on the Trident example's simulator-only extras a fault-injected `bay` sensor gives one `warn`
/// event for the sensor and one for its `cool` fan at the fault duty, the
/// reading coming back one each again, and nothing repeats while the state
/// stands. No fault, the heaters untouched.
#[test]
fn thermal_warnings_become_warn_events_once_per_change() {
    let cfg = kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            root().join("configs/sim/trident-manta-extras.kdl"),
            &LoadOptions::default(),
        )
        .unwrap(),
    );
    let bay = cfg.sensors.iter().find(|t| t.name == "bay").unwrap();
    let (dev, ch) = (bay.sensor.device, usize::from(bay.sensor.index));
    let r = Rig::new_with(11, &[], "trident-manta-ebb36", cfg);
    let c = r.client();
    let d = wait(&c, 30, |d| d.summary != Summary::Connecting);
    assert_eq!(d.summary, Summary::Idle, "{d:?}");
    c.call(Call::Subscribe(TopicsParams {
        topics: vec![Topic::Event],
    }))
    .unwrap();
    r.sleep(3000);
    let warns = |c: &LocalClient| -> Vec<String> {
        c.take_notifications()
            .into_iter()
            .filter_map(|n| match n {
                Notification::Event(e)
                    if e.level == Level::Warn && e.message.starts_with("thermal: ") =>
                {
                    Some(e.message)
                }
                _ => None,
            })
            .collect()
    };
    assert!(warns(&c).is_empty());
    let th = r
        .sim
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .device(dev)
        .thermal();
    th.lock().unwrap().channel_fault[ch] = Some(kiseki_sim::ChannelFault::Open);
    // Ten seconds of polls with the sensor open: one warning each, no stream.
    r.sleep(10_000);
    let w = warns(&c);
    assert_eq!(w.len(), 2, "{w:?}");
    assert!(
        w.iter()
            .any(|w| w.starts_with("thermal: temperature-sensor `bay`: ")),
        "{w:?}"
    );
    assert!(
        w.iter()
            .any(|w| w.starts_with("thermal: fan `bay-fan`: ") && w.contains("fault duty")),
        "{w:?}"
    );
    let d = c.state().unwrap();
    assert_eq!(d.summary, Summary::Idle, "{:?}", d.machine);
    // In the log too.
    let log: kiseki_api::LogResult = serde_json::from_value(
        c.call(Call::LogGet(kiseki_api::LogGetParams::default()))
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        log.events
            .iter()
            .filter(|e| e.message.starts_with("thermal: "))
            .count(),
        2
    );
    th.lock().unwrap().channel_fault[ch] = None;
    r.sleep(10_000);
    let w = warns(&c);
    assert_eq!(
        w,
        vec![
            "thermal: temperature-sensor `bay`: reading again".to_string(),
            "thermal: fan `bay-fan`: reading again, back to control".to_string()
        ]
    );
    assert_eq!(c.state().unwrap().summary, Summary::Idle);
}

/// `objects.subscribe` to every object; the answer as a [`Mirror`].
fn follow_everything(c: &LocalClient) -> Mirror {
    let list: ObjectsListResult =
        serde_json::from_value(c.call(Call::ObjectsList).unwrap()).unwrap();
    let r: ObjectsGetResult = serde_json::from_value(
        c.call(Call::ObjectsSubscribe(ObjectsSubscribeParams {
            select: [("*".to_string(), None)].into(),
            min_interval_s: None,
        }))
        .unwrap(),
    )
    .unwrap();
    let mut m = Mirror::new(&list);
    m.snapshot(r);
    m
}

/// One `subscribe` to `event` and `console` replays both logs: with both
/// filled by huge, escape-heavy text, each event message is cut and the two
/// replays together leave the new subscriber's outbox open (ksk-m1vw).
#[test]
fn event_and_console_replays_together_are_bounded() {
    use kiseki_printer::core::{CONSOLE_LOG_BYTES, EVENT_LOG_BYTES, EVENT_TEXT_KEPT};
    const FAILS: u32 = 20;
    let dir = std::env::temp_dir().join(format!("kiseki-printer-replays-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let clock = kiseki_time::World::new(21);
    let (mut source, sim) = kiseki_printer::sim_source(SimOptions {
        clock: Some(clock.clone()),
        seed: 21,
        ..SimOptions::default()
    });
    // The first bring-ups fail with a huge error, each one an event.
    let mut calls = 0;
    let source: kiseki_printer::LinkSource = Box::new(move |cfg, p| {
        calls += 1;
        if calls <= FAILS {
            Err("\u{1}".repeat(100_000))
        } else {
            source(cfg, p)
        }
    });
    let mut opts = DaemonOptions::new("ender3-skr-mini-test-fixture", Ok(config()), source, &dir);
    opts.retry = None;
    let daemon = Daemon::spawn(&clock, opts).unwrap();
    let rig = Rig {
        clock,
        daemon: Some(daemon),
        sim,
        dir,
    };
    let b = rig.client();
    for _ in 0..FAILS {
        wait(&b, 30, |d| d.summary == Summary::NoDevice);
        // The last one succeeds; the others answer with the error.
        let _ = b.call(Call::SessionReconnect);
    }
    wait(&b, 30, |d| d.summary == Summary::Idle);
    let ctl = "\u{1}".repeat(4000);
    for _ in 0..20 {
        gcode(&b, &format!("M118 {ctl}")).unwrap();
    }
    let a = rig.client();
    a.call(Call::Subscribe(TopicsParams {
        topics: vec![Topic::Event, Topic::Console],
    }))
    .unwrap();
    let out = kiseki_printer::server::Outbox::default();
    let (mut events, mut console, mut cut) = (0, 0, 0);
    for n in a.take_notifications() {
        let m = kiseki_api::ServerMessage::Notification(n.clone());
        match &n {
            Notification::Event(e) => {
                assert!(e.message.len() <= EVENT_TEXT_KEPT + " (truncated)".len());
                cut += usize::from(e.message.ends_with(" (truncated)"));
                events += m.to_line().len();
            }
            Notification::Console(_) => console += m.to_line().len(),
            _ => {}
        }
        out.send(&std::sync::Arc::new(m));
    }
    assert!(cut > 3, "long messages replayed cut: {cut}");
    assert!(
        events > EVENT_LOG_BYTES / 2 && events <= EVENT_LOG_BYTES,
        "{events}"
    );
    assert!(
        console > CONSOLE_LOG_BYTES / 2 && console <= CONSOLE_LOG_BYTES,
        "{console}"
    );
    assert!(
        !out.closed(),
        "{events} + {console} bytes closed the outbox"
    );
}
