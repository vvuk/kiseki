// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Sessions and extension hosts on the simulated Ender 3 in virtual time,
//! with the stand-in host of `standin.rs`: accepted semantics (a loop of
//! moves is one run, a slow script a planned stop), how a session ends
//! (abort, emergency stop, a host that dies or hangs, a client that
//! leaves, a shutdown), a plugin command in a job, `needs`, and lockstep
//! (the same seed gives the same log).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::standin::{self, Host, Script, gcode, home, idle, move_x};
use kiseki_api::ext::{
    MotionPositionResult, SessionCallParams, SessionCloseParams, SessionOpenResult, SessionPa,
};
use kiseki_api::{
    AbortEffect, AbortResult, ApiError, Call, ErrorCode, GcodeRunParams, HeaterSetTargetParams,
    HomeParams, JobStartParams, LogGetParams, LogResult, OutputResult, StateDoc, Summary,
};
use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_machine::sim::SimOptions;
use kiseki_printer::{Daemon, DaemonOptions, HostLimits, LocalClient};
use kiseki_time::Clock;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The fixture Ender with four plugins: `tune` (needs motion), `regs`
/// (motion and driver-registers), `writer` (motion and driver-write) and
/// `reader` (nothing).
pub fn config(tag: &str, keep: u32) -> PrinterConfig {
    let dir = std::env::temp_dir().join(format!("kiseki-ext-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for d in ["tune", "regs", "writer", "reader"] {
        std::fs::create_dir_all(dir.join(d)).unwrap();
    }
    std::fs::write(
        dir.join("tune/plugin.kdl"),
        r#"plugin "tune" version="1.0" api=0 license="MPL-2.0"
extension exec="tune"
needs "motion"
command "TUNE" {
    param "N" type="number" default=3 min=0 max=1000
    param "SCALE" type="number" default=0.5
    param "MODE" type="string" default="plain"
    param "WET" type="bool" default=#false
}
command "OTHER"
option "keep" type="number" default=10
option "name" type="string" default="x"
"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("reader/plugin.kdl"),
        r#"plugin "reader" version="1.0" api=0 license="MPL-2.0"
extension exec="reader"
command "PEEK"
"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("regs/plugin.kdl"),
        r#"plugin "regs" version="1.0" api=0 license="MPL-2.0"
extension exec="regs"
needs "motion" "driver-registers"
command "REGS"
"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("writer/plugin.kdl"),
        r#"plugin "writer" version="1.0" api=0 license="MPL-2.0"
extension exec="writer"
needs "motion" "driver-write"
command "WRITE"
"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("top.kdl"),
        format!(
            r#"format-version 1
include "ender3-skr-mini-test-fixture.kdl"
plugin "tune" path="tune" {{
    keep {keep}
}}
plugin "regs" path="regs"
plugin "writer" path="writer"
plugin "reader" path="reader"
gcode-macro "AROUND" {{
    gcode """
        ECHO before
        TUNE N=2 MODE=macro
        ECHO after
        """
}}
gcode-macro "TOFF" {{
    gcode "SET_TMC_FIELD STEPPER=stepper-x FIELD=toff VALUE=3"
}}
gcode-macro "PARK" {{
    gcode """
        G1 X30 F600
        G1 X50
        M104 S0
        TUNE N=1
        """
}}
"#
        ),
    )
    .unwrap();
    let cfg = PrinterConfig::load(
        dir.join("top.kdl"),
        &LoadOptions {
            board_dirs: vec![root().join("configs/boards")],
            include_dirs: vec![root().join("configs/printers")],
            ..Default::default()
        },
    )
    .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    kiseki_machine::sim::with_model_calibration(cfg)
}

pub struct Rig {
    pub clock: Clock,
    daemon: Option<Daemon>,
    dir: PathBuf,
    /// What a `config.reload` loads.
    next: Arc<Mutex<PrinterConfig>>,
    hosts: Mutex<Vec<standin::Running>>,
    sim: kiseki_printer::SimSlot,
}

impl Rig {
    /// Up, homed, with `files` in the G-code directory.
    pub fn up(seed: u64, tag: &str, files: &[(&str, &str)]) -> (Rig, LocalClient) {
        let dir = std::env::temp_dir().join(format!("kiseki-ext-gc-{tag}-{}", std::process::id()));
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
        let cfg = config(tag, 7);
        let next = Arc::new(Mutex::new(cfg.clone()));
        let mut opts = DaemonOptions::new("ext", Ok(cfg), source, &dir);
        opts.job_status_interval = Duration::from_millis(100);
        let n = next.clone();
        opts.reload = Some(Box::new(move || Ok(n.lock().unwrap().clone())));
        let daemon = Daemon::spawn(&clock, opts).unwrap();
        let r = Rig {
            clock,
            daemon: Some(daemon),
            dir,
            next,
            hosts: Mutex::default(),
            sim,
        };
        let c = r.client();
        c.wait_state(Duration::from_secs(30), |d| d.summary == Summary::Idle)
            .expect("idle");
        c.call(Call::MachineEnable).unwrap();
        c.call(Call::MachineHome(HomeParams { axes: Vec::new() }))
            .unwrap();
        run(&c, "G1 X10 Y100 Z10 F6000").unwrap();
        (r, c)
    }
    pub fn client(&self) -> LocalClient {
        self.daemon.as_ref().unwrap().handle().client()
    }
    /// A host for `plugin`; hung after 0.3 s of real time.
    pub fn host(
        &self,
        plugin: &str,
        script: impl FnMut(&mut Host, &kiseki_api::ext::ExtInvokeParams) -> Result<Vec<String>, String>
        + Send
        + 'static,
    ) {
        let s: Script = Box::new(script);
        let limits = HostLimits {
            in_session: Duration::from_millis(300),
            idle: Duration::from_millis(300),
        };
        let h = standin::start(&self.daemon.as_ref().unwrap().handle(), plugin, limits, s);
        self.hosts.lock().unwrap().push(h);
        self.clock.sleep(Duration::from_millis(20));
    }
    fn runs(&self) -> u64 {
        let h = self.daemon.as_ref().unwrap().handle();
        h.machine().unwrap().motion_stats().runs
    }
    fn idle(&self) -> bool {
        let h = self.daemon.as_ref().unwrap().handle();
        h.machine().unwrap().queue_health().idle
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
        // Every bridge has ended, so every host's thread does.
        if !std::thread::panicking() {
            for h in self.hosts.get_mut().unwrap().drain(..) {
                h.check();
            }
        }
    }
}

pub fn line(l: &str) -> Call {
    Call::GcodeRun(GcodeRunParams { line: l.into() })
}

fn output(v: Value) -> Vec<String> {
    serde_json::from_value::<OutputResult>(v).unwrap().output
}

pub fn run(c: &LocalClient, l: &str) -> Result<Vec<String>, ApiError> {
    c.call(line(l)).map(output)
}

fn position(c: &LocalClient) -> MotionPositionResult {
    serde_json::from_value(c.call(Call::MotionPosition).unwrap()).unwrap()
}

pub fn open(c: &LocalClient) -> u64 {
    let v = c.call(Call::SessionOpen).unwrap();
    serde_json::from_value::<SessionOpenResult>(v)
        .unwrap()
        .session
}

pub fn in_session(session: u64, p: SessionCallParams) -> Call {
    Call::SessionCall(SessionCallParams { session, ..p })
}

pub fn close(session: u64) -> Call {
    Call::SessionClose(SessionCloseParams { session })
}

fn log(c: &LocalClient) -> Vec<String> {
    let r: LogResult = serde_json::from_value(
        c.call(Call::LogGet(LogGetParams {
            after: None,
            limit: None,
        }))
        .unwrap(),
    )
    .unwrap();
    r.events
        .iter()
        .map(|e| format!("{:.6} {:?} {}", e.t_s, e.level, e.message))
        .collect()
}

fn target(d: &StateDoc, heater: &str) -> f64 {
    d.heaters.iter().find(|h| h.name == heater).unwrap().target
}

fn abort(c: &LocalClient) -> AbortResult {
    serde_json::from_value(c.call(Call::MachineAbort).unwrap()).unwrap()
}

/// The machine after a session was broken off: ready, homed, at rest, and
/// short of `end`.
fn stopped_before(r: &Rig, c: &LocalClient, end: f64) {
    let d = c.state().unwrap();
    assert_eq!(d.summary, Summary::Idle, "{d:?}");
    assert_eq!(d.machine.as_ref().unwrap().state, "ready");
    let p = position(c);
    let (q, l) = (p.queued.x.expect("homed"), p.live.x.expect("homed"));
    assert!(r.idle());
    assert!((q - l).abs() < 0.05, "{p:?}");
    assert!(
        l > 10.0 && l < end - 1.0,
        "stopped at {l}, not before {end}"
    );
}

/// `n` moves of 1 mm in X from 10 at 50 mm/s.
fn moves(h: &mut Host, n: usize) -> Result<(), String> {
    for i in 1..=n {
        h.x(10.0 + i as f64, 50.0).map_err(|e| e.message)?;
    }
    Ok(())
}

#[test]
fn a_loop_of_awaited_moves_is_one_run_and_a_slow_script_stops_as_planned() {
    let (r, c) = Rig::up(1, "loop", &[]);
    r.host("tune", |h, p| {
        moves(h, 180)?;
        // The awaits resolved with the motion still running.
        let e: MotionPositionResult =
            serde_json::from_value(h.call(Call::MotionPosition).unwrap()).unwrap();
        assert_eq!(e.queued.x, Some(190.0));
        assert!(e.live.x.unwrap() < 189.0, "{e:?}");
        if p.params["N"] == json!(1) {
            h.sleep(10.0);
            h.x(100.0, 50.0).map_err(|e| e.message)?;
        }
        Ok(vec![format!("{} moves", 180)])
    });
    let before = r.runs();
    assert_eq!(run(&c, "TUNE").unwrap(), ["180 moves"]);
    assert_eq!(r.runs() - before, 1, "one lookahead run");
    // Answered with the motion finished, as any console line.
    assert_eq!(position(&c).live.x.map(f64::round), Some(190.0));
    run(&c, "G1 X10 F6000").unwrap();
    let before = r.runs();
    run(&c, "TUNE N=1").unwrap();
    assert_eq!(r.runs() - before, 2, "a pause between two runs");
    assert_eq!(c.state().unwrap().summary, Summary::Idle);
}

#[test]
fn every_operation_and_what_the_host_is_given() {
    let (r, c) = Rig::up(2, "ops", &[]);
    r.host("tune", |h, p| {
        assert_eq!(p.command, "TUNE");
        assert_eq!(
            serde_json::to_value(&p.params).unwrap(),
            json!({"N": 4, "SCALE": 0.25, "MODE": "a b", "WET": true})
        );
        let hello = h.hello.clone().unwrap();
        assert!(hello.lockstep && hello.now > 0.0);
        assert_eq!(
            serde_json::to_value(&hello.options).unwrap(),
            json!({"keep": 7, "name": "x"})
        );
        h.op(home(&["x"])).unwrap();
        assert_eq!(h.op(home(&["q"])).unwrap_err().code, ErrorCode::Refused);
        h.op(SessionCallParams {
            pa: Some(SessionPa {
                advance: Some(0.05),
                smooth_time: None,
            }),
            ..Default::default()
        })
        .unwrap();
        h.gcode("M104 S50").unwrap();
        let out = h.gcode("M114").unwrap();
        assert!(!out.is_empty(), "a line's output is its answer");
        h.x(60.0, 100.0).unwrap();
        h.idle().unwrap();
        let q: MotionPositionResult =
            serde_json::from_value(h.call(Call::MotionPosition).unwrap()).unwrap();
        assert!((q.live.x.unwrap() - 60.0).abs() < 0.05, "{q:?}");
        // Refused operations leave the session open.
        for bad in [
            move_x(1e6, 100.0),
            move_x(20.0, 0.0),
            move_x(f64::NAN, 100.0),
            gcode("G1 X20\nG1 X30"),
            gcode("G1 Xx"),
            gcode("NO_SUCH_COMMAND"),
            // One session, one command.
            gcode("OTHER"),
            gcode("AROUND"),
            SessionCallParams::default(),
        ] {
            let e = h.op(bad.clone()).unwrap_err();
            assert!(
                matches!(e.code, ErrorCode::Refused | ErrorCode::BadRequest),
                "{bad:?}: {e:?}"
            );
        }
        // Its own session ends with the command, not before.
        let s = h.session;
        assert_eq!(h.call(close(s)).unwrap_err().code, ErrorCode::State);
        h.x(70.0, 100.0).unwrap();
        h.log("half way");
        Ok(vec!["one".into(), "two".into()])
    });
    let out = run(&c, r#"TUNE N=4 SCALE=0.25 MODE="a b" WET=true"#).unwrap();
    assert_eq!(out.join("\n"), "one\ntwo");
    let d = c.state().unwrap();
    assert_eq!(target(&d, "hotend"), 50.0);
    assert!(log(&c).iter().any(|l| l.ends_with("plugin tune: half way")));
    // Refused before the host hears of it.
    for l in ["TUNE N=2000", "TUNE WARP=1", "TUNE N=x"] {
        assert_eq!(run(&c, l).unwrap_err().code, ErrorCode::Refused, "{l}");
    }
}

#[test]
fn macros_batches_and_a_failed_command() {
    let (r, c) = Rig::up(3, "macro", &[]);
    r.host("tune", |h, p| {
        h.x(20.0, 100.0).map_err(|e| e.message)?;
        match p.params["N"].as_i64() {
            Some(9) => Err("no peak found".into()),
            _ => Ok(vec![p.params["MODE"].as_str().unwrap().to_string()]),
        }
    });
    let out = run(&c, "AROUND").unwrap().join("\n");
    assert_eq!(out, "before\nmacro\nafter");
    let e = run(&c, "TUNE N=9").unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused);
    assert!(e.message.contains("TUNE: no peak found"), "{}", e.message);
    let b: kiseki_api::BatchResult = serde_json::from_value(
        c.call(Call::GcodeBatch(kiseki_api::GcodeBatchParams {
            lines: vec!["TUNE".into(), "TUNE N=9".into(), "G4 P1".into()],
            stats: false,
        }))
        .unwrap(),
    )
    .unwrap();
    assert_eq!((b.lines, b.failed.unwrap().line), (1, 2));
}

/// `machine.abort` with minutes of motion queued: the command ends
/// `cancelled` after a planned stop, the machine stays ready, homed and
/// hot, the host is told, and its later calls are refused.
#[test]
fn abort_in_a_session_is_a_planned_stop() {
    let (r, c) = Rig::up(4, "abort", &[]);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let s = seen.clone();
    r.host("tune", move |h, _| {
        h.gcode("M104 S60").unwrap();
        let mut n = 0;
        let e = loop {
            n += 1;
            if let Err(e) = h.x(10.0 + f64::from(n), 5.0) {
                break e;
            }
        };
        let late = h.x(200.0, 100.0).unwrap_err();
        s.lock()
            .unwrap()
            .extend([e.code, late.code].map(|c| format!("{c:?}")));
        s.lock().unwrap().extend(h.cancelled());
        Err("cleaned up".into())
    });
    let id = c.send(line("TUNE"));
    r.clock.sleep(Duration::from_secs(8));
    let a = abort(&c);
    assert_eq!(a.effect, AbortEffect::Signalled);
    let t = r.clock.now();
    let e = c
        .wait(Some(id), Duration::from_secs(60))
        .unwrap()
        .into_result()
        .unwrap_err();
    assert!(r.clock.elapsed(t) < Duration::from_secs(3));
    assert_eq!(e.code, ErrorCode::Cancelled, "{e:?}");
    stopped_before(&r, &c, 60.0);
    assert_eq!(target(&c.state().unwrap(), "hotend"), 60.0);
    let seen = seen.lock().unwrap();
    // The call under way is cancelled; one sent just after is refused.
    assert!(
        matches!(seen[0].as_str(), "Cancelled" | "State"),
        "{seen:?}"
    );
    assert_eq!(seen[1..], ["State", "aborted (machine.abort)"]);
    // The next command is not touched by it.
    run(&c, "G1 X20 F6000").unwrap();
}

/// An abort ends an operation that waits (a heat wait: heaters off, as on
/// the console) or drains, without a fault.
#[test]
fn abort_ends_a_waiting_operation_without_a_fault() {
    for (seed, op) in [(5, gcode("M109 S200")), (6, idle())] {
        let (r, c) = Rig::up(seed, "abort-wait", &[]);
        let heat = op.gcode.is_some();
        r.host("tune", move |h, _| {
            h.x(100.0, 5.0).unwrap();
            if heat {
                h.op(idle()).map_err(|e| e.message)?;
            }
            let e = h.op(op.clone()).unwrap_err();
            if !heat {
                assert_eq!(e.code, ErrorCode::Cancelled);
            }
            assert!(e.message.contains("aborted"), "{e:?}");
            Err(e.message)
        });
        let id = c.send(line("TUNE"));
        r.clock
            .sleep(Duration::from_secs(if heat { 22 } else { 5 }));
        abort(&c);
        let e = c
            .wait(Some(id), Duration::from_secs(60))
            .unwrap()
            .into_result()
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::Cancelled, "{e:?}");
        let d = c.state().unwrap();
        assert_eq!(d.machine.as_ref().unwrap().state, "ready", "{d:?}");
        assert_eq!(target(&d, "hotend"), 0.0);
        run(&c, "G1 X20 F6000").unwrap();
    }
}

#[test]
fn estop_in_a_session_halts_and_refuses_the_rest() {
    let (r, c) = Rig::up(7, "estop", &[]);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let s = seen.clone();
    r.host("tune", move |h, _| {
        h.gcode("M104 S60").unwrap();
        moves(h, 5)?;
        let e = h.idle().unwrap_err();
        let late = h.x(200.0, 100.0).unwrap_err();
        *s.lock().unwrap() = vec![e.code, late.code];
        Err("stopped".into())
    });
    let id = c.send(line("TUNE"));
    r.clock.sleep(Duration::from_millis(50));
    c.call(Call::Estop).unwrap();
    let e = c
        .wait(Some(id), Duration::from_secs(5))
        .unwrap()
        .into_result()
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Fault, "{e:?}");
    let d = c.state().unwrap();
    assert_eq!(d.summary, Summary::Faulted);
    assert_eq!(target(&d, "hotend"), 0.0);
    assert_eq!(
        *seen.lock().unwrap(),
        [ErrorCode::Cancelled, ErrorCode::State]
    );
    assert_eq!(
        c.call(Call::SessionOpen).unwrap_err().code,
        ErrorCode::State
    );
}

/// The plugin's own `M112`, with its command open: as a line of the session,
/// and as a `gcode.run`, which would otherwise wait for itself.
#[test]
fn m112_from_a_plugin_is_an_estop() {
    let (r, c) = Rig::up(73, "m112", &[]);
    r.host("tune", |h, p| {
        moves(h, 5)?;
        if p.params["N"].as_i64() == Some(1) {
            h.gcode("M112").unwrap_err();
        } else {
            h.call(line("M112")).unwrap();
        }
        Err("stopped".into())
    });
    for n in [1, 2] {
        let e = run(&c, &format!("TUNE N={n}")).unwrap_err();
        assert_eq!(e.code, ErrorCode::Fault, "{e:?}");
        assert_eq!(c.state().unwrap().summary, Summary::Faulted);
        run(&c, "M999").unwrap_err();
        c.call(Call::MachineRecover).unwrap();
        assert_eq!(c.state().unwrap().summary, Summary::Idle);
        c.call(Call::MachineHome(HomeParams { axes: Vec::new() }))
            .unwrap();
    }
}

/// The host exits or hangs with motion queued: a planned stop, the machine
/// ready. The heaters its command raised are turned off; in a job the job
/// fails and turns every heater off.
#[test]
fn a_host_that_dies_or_hangs_stops_the_motion_only() {
    for (seed, hang, job) in [
        (10, false, false),
        (11, true, false),
        (12, false, true),
        (13, true, true),
    ] {
        let (r, c) = Rig::up(seed, "dead", &[("p.gcode", "M104 S60\nTUNE\nG1 X200\n")]);
        r.host("tune", move |h, _| {
            h.gcode("M140 S50").unwrap();
            moves(h, 100)?;
            if hang { h.hang() } else { h.die() }
        });
        let why = if hang { "did not yield" } else { "exited" };
        if job {
            c.call(Call::JobStart(JobStartParams {
                file: "p.gcode".into(),
                run: None,
            }))
            .unwrap();
            let d = c
                .wait_state(Duration::from_secs(60), |d| d.last_job.is_some())
                .unwrap();
            let j = &d.last_job.as_ref().unwrap().status;
            assert_eq!(j.state, "failed");
            assert!(format!("{j:?}").contains(why), "{j:?}");
            assert_eq!(target(&d, "hotend") + target(&d, "bed"), 0.0);
        } else {
            let e = run(&c, "TUNE").unwrap_err();
            assert_eq!(e.code, ErrorCode::Refused);
            assert!(e.message.contains(why), "{}", e.message);
            assert_eq!(target(&c.state().unwrap(), "bed"), 0.0);
        }
        stopped_before(&r, &c, 110.0);
        let e = run(&c, "TUNE").unwrap_err();
        assert!(e.message.contains("plugin tune is not running"), "{e:?}");
        // Another host may take its place.
        r.host("tune", |_, _| Ok(vec!["back".into()]));
        assert_eq!(run(&c, "TUNE").unwrap(), ["back"]);
    }
}

/// A plugin command as the job: paused, it takes no operation until the
/// resume; heater lines run meanwhile; a cancel stops the motion and turns
/// the heaters off.
#[test]
fn a_plugin_command_as_the_job_pauses_and_cancels() {
    let (r, c) = Rig::up(14, "job", &[]);
    let count = Arc::new(Mutex::new((0, String::new())));
    let n = count.clone();
    r.host("tune", move |h, _| {
        for i in 1..1000 {
            let x = if i % 2 == 0 { 20.0 } else { 30.0 };
            if let Err(e) = h.x(x, 20.0) {
                n.lock().unwrap().1 = format!("{:?}", e.code);
                return Err(e.message);
            }
            n.lock().unwrap().0 = i;
        }
        Ok(Vec::new())
    });
    let start = |run: &str| {
        c.call(Call::JobStart(JobStartParams {
            file: String::new(),
            run: Some(run.into()),
        }))
    };
    // Refused at the start, not as a failed job.
    assert_eq!(
        start("TUNE N=5000").unwrap_err().code,
        ErrorCode::BadRequest
    );
    assert!(start("PEEK").unwrap_err().message.contains("not running"));
    start("TUNE").unwrap();
    r.clock.sleep(Duration::from_secs(5));
    c.call(Call::JobPause).unwrap();
    c.wait_state(Duration::from_secs(30), |d| d.summary == Summary::Paused)
        .unwrap();
    let at = count.lock().unwrap().0;
    run(&c, "M104 S70").unwrap();
    assert!(run(&c, "TUNE").is_err(), "not from the console in a job");
    r.clock.sleep(Duration::from_secs(20));
    assert!(count.lock().unwrap().0 <= at + 1, "paused");
    assert!(r.idle());
    c.call(Call::JobResume).unwrap();
    r.clock.sleep(Duration::from_secs(5));
    assert!(count.lock().unwrap().0 > at + 2, "resumed");
    c.call(Call::JobCancel).unwrap();
    let d = c
        .wait_state(Duration::from_secs(30), |d| d.last_job.is_some())
        .unwrap();
    assert_eq!(d.last_job.as_ref().unwrap().status.state, "cancelled");
    assert_eq!(target(&d, "hotend"), 0.0);
    assert_eq!(d.machine.as_ref().unwrap().state, "ready");
    r.clock.sleep(Duration::from_millis(50));
    assert_eq!(count.lock().unwrap().1, "Cancelled");
}

/// A client's own session: only its client uses it, nothing else queued
/// runs until it ends, and a call after that is refused.
#[test]
fn a_client_session_is_exclusive_and_over_once_closed() {
    let (r, c) = Rig::up(15, "client", &[]);
    let other = r.client();
    let s = open(&c);
    // Two that wait: a second session and a console line.
    let second = other.send(Call::SessionOpen);
    let console = other.send(line("G1 X50 F6000"));
    for x in 11..60 {
        c.call(in_session(s, move_x(f64::from(x), 20.0))).unwrap();
    }
    assert_eq!(
        other.call(in_session(s, idle())).unwrap_err().code,
        ErrorCode::State
    );
    assert!(!other.answered(second) && !other.answered(console));
    // No job waits behind an open session.
    let e = other
        .call(Call::JobStart(JobStartParams {
            file: "x.gcode".into(),
            run: None,
        }))
        .unwrap_err();
    assert!(e.message.contains("a session is running"), "{e:?}");
    // Not idle: `heater.off_all` is refused.
    assert!(other.call(Call::HeaterOffAll).is_err());
    // Calls sent before the close run; its answer waits for the motion.
    let last = c.send(in_session(s, move_x(65.0, 20.0)));
    c.call(close(s)).unwrap();
    assert!(c.answered(last));
    assert!(r.idle());
    for call in [in_session(s, move_x(5.0, 20.0)), close(s)] {
        let e = c.call(call).unwrap_err();
        assert_eq!(e.code, ErrorCode::State, "{e:?}");
        assert!(e.message.contains("has ended"), "{e:?}");
    }
    let v = other
        .wait(Some(second), Duration::from_secs(1))
        .unwrap()
        .into_result()
        .unwrap();
    let s2 = serde_json::from_value::<SessionOpenResult>(v)
        .unwrap()
        .session;
    assert!(s2 > s);
    assert!(!other.answered(console));
    other.call(close(s2)).unwrap();
    assert!(other.wait(Some(console), Duration::from_secs(60)).is_some());
}

/// A client that leaves its session open with motion queued: a planned
/// stop, and the queue goes on. One that has left before its turn holds
/// nothing up.
#[test]
fn a_client_that_leaves_ends_its_session() {
    let (r, c) = Rig::up(16, "leave", &[]);
    let gone = r.client();
    let s = open(&gone);
    let early = r.client();
    early.send(Call::SessionOpen);
    for x in 11..60 {
        gone.send(in_session(s, move_x(f64::from(x), 5.0)));
    }
    r.clock.sleep(Duration::from_secs(5));
    drop(early);
    drop(gone);
    let id = c.send(line("M114"));
    assert!(c.wait(Some(id), Duration::from_secs(10)).is_some());
    stopped_before(&r, &c, 59.0);
}

/// `machine.abort` ends an idle client session; a shutdown ends one with
/// motion queued ([`Rig`]'s drop).
#[test]
fn abort_and_shutdown_end_a_client_session() {
    let (r, c) = Rig::up(17, "client-abort", &[]);
    let s = open(&c);
    r.clock.sleep(Duration::from_secs(1));
    assert_eq!(abort(&c).effect, AbortEffect::Signalled);
    r.clock.sleep(Duration::from_millis(200));
    let e = c.call(in_session(s, idle())).unwrap_err();
    assert!(e.message.contains("aborted"), "{e:?}");
    let s = open(&c);
    for x in 11..40 {
        c.send(in_session(s, move_x(f64::from(x), 5.0)));
    }
    r.clock.sleep(Duration::from_secs(1));
    let (clock, t) = (r.clock.clone(), r.clock.now());
    drop(r);
    assert!(clock.elapsed(t) < Duration::from_secs(3));
}

#[test]
fn needs_limit_what_a_plugin_calls() {
    let (r, c) = Rig::up(18, "needs", &[]);
    r.host("reader", |h, _| {
        let codes: Vec<ErrorCode> = [
            Call::SessionOpen,
            Call::HeaterSetTarget(HeaterSetTargetParams {
                heater: "hotend".into(),
                target: 50.0,
            }),
            line("G28"),
            Call::MachineAbort,
            Call::ConfigReload,
            Call::MachineRecover,
        ]
        .into_iter()
        .map(|c| h.call(c).unwrap_err().code)
        .collect();
        assert_eq!(codes, [ErrorCode::Forbidden; 6]);
        let e = h.x(20.0, 100.0).unwrap_err();
        assert_eq!(e.code, ErrorCode::Forbidden);
        assert!(e.message.contains(r#"needs "motion""#), "{}", e.message);
        // Reads are free.
        h.call(Call::StateGet).unwrap();
        h.call(Call::MotionPosition).unwrap();
        // Not understood: answered, the host goes on.
        // (Under the id of the next request, whose answer comes behind it.)
        let id = h.ask(&Call::StateGet);
        h.answer(id).unwrap();
        h.raw(&format!(r#"{{"id":{},"method":"ext.warp"}}"#, id + 1));
        let id = h.ask(&Call::StateGet);
        assert_eq!(h.answer(id).unwrap_err().code, ErrorCode::UnknownMethod);
        Ok(vec!["ok".into()])
    });
    assert_eq!(run(&c, "PEEK").unwrap(), ["ok"]);
    assert_eq!(target(&c.state().unwrap(), "hotend"), 0.0);
    r.host("tune", |h, _| {
        assert_eq!(
            h.call(Call::MachineRecover).unwrap_err().code,
            ErrorCode::Forbidden
        );
        h.call(Call::HeaterSetTarget(HeaterSetTargetParams {
            heater: "bed".into(),
            target: 40.0,
        }))
        .unwrap();
        Ok(Vec::new())
    });
    run(&c, "TUNE").unwrap();
    assert_eq!(target(&c.state().unwrap(), "bed"), 40.0);
}

/// Who may be a host, and that a reload ends the host of a plugin whose
/// options changed and no other.
#[test]
fn hosts_are_checked_at_hello_and_end_with_their_config() {
    let (r, c) = Rig::up(19, "hello", &[]);
    let echo = |_: &mut Host, _: &kiseki_api::ext::ExtInvokeParams| Ok(vec!["hi".to_string()]);
    r.host("tune", echo);
    r.host("reader", echo);
    r.host("tune", echo);
    r.host("nobody", echo);
    let h = r.daemon.as_ref().unwrap().handle();
    let limits = HostLimits::default();
    let odd = standin::start_with(&h, r#"{"id":0,"method":"state.get"}"#, limits);
    r.hosts.lock().unwrap().push(odd);
    r.clock.sleep(Duration::from_millis(20));
    let l = log(&c).join("\n");
    for w in [
        "plugin tune: running (host version 1.2)",
        "plugin tune has a host already",
        "the config names no plugin `nobody`",
        "its first message was not ext.hello",
    ] {
        assert!(l.contains(w), "{w}: {l}");
    }
    assert_eq!(run(&c, "TUNE").unwrap(), ["hi"]);
    *r.next.lock().unwrap() = config("hello2", 8);
    c.call(Call::ConfigReload).unwrap();
    r.clock.sleep(Duration::from_millis(50));
    assert!(run(&c, "TUNE").unwrap_err().message.contains("not running"));
}

/// A host cannot open a session behind its own command: the two would wait
/// for each other.
#[test]
fn a_host_opens_no_session_in_its_command() {
    let (r, c) = Rig::up(20, "own", &[]);
    r.host("tune", |h, _| {
        let e = h.call(Call::SessionOpen).unwrap_err();
        assert_eq!(e.code, ErrorCode::Busy);
        Ok(vec![e.message])
    });
    let out = run(&c, "TUNE").unwrap();
    assert!(out[0].contains("use session.call"), "{out:?}");
    run(&c, "M114").unwrap();
}

/// What a run leaves behind: every event with its time, the output and the
/// end time.
fn story(seed: u64, perturb: Option<u64>) -> Vec<String> {
    let (r, c) = Rig::up(seed, "story", &[]);
    r.clock.world().unwrap().set_perturbation(perturb);
    r.host("tune", |h, _| {
        let mut out = Vec::new();
        for i in 0..40 {
            h.x(20.0 + f64::from(i % 7) * 3.0, 80.0)
                .map_err(|e| e.message)?;
            if i % 10 == 0 {
                h.sleep(0.7);
                let p = h.call(Call::MotionPosition).unwrap();
                h.log(&format!("{i} at {:.6}: {p}", h.now));
                out.push(p.to_string());
            }
        }
        Ok(out)
    });
    r.host("reader", |h, _| {
        h.sleep(0.25);
        Ok(vec![format!("{:.6}", h.now)])
    });
    let mut v = run(&c, "TUNE").unwrap();
    v.extend(run(&c, "PEEK").unwrap());
    r.host("tune", |h, _| {
        moves(h, 30)?;
        h.die()
    });
    v.push(run(&c, "TUNE").unwrap_or_else(|e| vec![e.message]).join(""));
    v.extend(log(&c));
    v.push(format!("{}", r.clock.world().unwrap().now_ns()));
    v
}

#[test]
fn the_same_seed_gives_the_same_log() {
    let a = story(21, None);
    assert!(a.iter().any(|l| l.contains("plugin tune: 30 at")), "{a:?}");
    assert_eq!(a, story(21, None));
    // Whatever the real speed of the threads.
    assert_eq!(a, story(21, Some(5)));
}

fn set_target(heater: &str, target: f64) -> Call {
    Call::HeaterSetTarget(HeaterSetTargetParams {
        heater: heater.into(),
        target,
    })
}

fn hotend(c: &LocalClient) -> f64 {
    target(&c.state().unwrap(), "hotend")
}

fn part_fan(r: &Rig) -> f64 {
    let m = r.daemon.as_ref().unwrap().handle().machine().unwrap();
    let f = m.fans();
    f.iter().find(|f| f.name == "part").unwrap().duty
}

/// How a session is broken off.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Break {
    Leaves,
    HostDies,
    Aborted,
}

const BREAKS: [Break; 3] = [Break::Leaves, Break::HostDies, Break::Aborted];

/// Run `lines` in a session, each accepted, and break it off with its
/// motion queued. Returns once the queue goes on.
fn broken_off(r: &Rig, c: &LocalClient, how: Break, lines: Vec<String>) {
    match how {
        Break::HostDies => {
            r.host("tune", move |h, _| {
                for l in &lines {
                    h.gcode(l).unwrap();
                }
                h.die()
            });
            let e = run(c, "TUNE").unwrap_err();
            assert!(e.message.contains("exited"), "{e:?}");
        }
        Break::Leaves | Break::Aborted => {
            let own = r.client();
            let s = open(&own);
            for l in &lines {
                own.call(in_session(s, gcode(l))).unwrap();
            }
            assert!(!r.idle());
            if how == Break::Aborted {
                abort(c);
                run(c, "M114").unwrap();
            }
            drop(own);
        }
    }
    run(c, "M114").unwrap();
    assert!(r.idle());
}

/// What a session set lower and was accepted holds when its motion is
/// dropped, by whatever breaks it off, and by whatever name it was set.
#[test]
fn an_accepted_lower_target_is_not_lost_with_the_motion() {
    for (seed, how) in (30..).zip(BREAKS) {
        let (r, c) = Rig::up(seed, "lost", &[]);
        for (on, off, heater, fan) in [
            ("M104 S60", "M104 S0", 0.0, 0.0),
            (
                "SET_HEATER_TEMPERATURE HEATER=hotend TARGET=60",
                "SET_HEATER_TEMPERATURE HEATER=hotend TARGET=0",
                0.0,
                0.0,
            ),
            ("M104 S60", "M104 S45", 45.0, 0.0),
            // A raise that was dropped is not made up for.
            ("M104 S60", "M104 S70", 60.0, 1.0),
        ] {
            // Set by a person: not the session's to turn off.
            run(&c, on).unwrap();
            run(&c, "M106 S255").unwrap();
            run(&c, "G1 X10 F6000").unwrap();
            run(&c, "M400").unwrap();
            let mut lines: Vec<String> = (11..60).map(|x| format!("G1 X{x} F600")).collect();
            lines.push(off.into());
            if fan == 0.0 {
                lines.push("M107".into());
            }
            broken_off(&r, &c, how, lines);
            assert_eq!(hotend(&c), heater, "{how:?} {off}");
            assert_eq!(part_fan(&r), fan, "{how:?} {off}");
        }
    }
}

/// Nobody drives the session any more: the heaters it raised go off, by a
/// line or by an action; one a person has set since stays, and so does
/// every one when a person aborts.
#[test]
fn a_session_nobody_drives_turns_off_the_heaters_it_raised() {
    for (seed, how) in (33..).zip(BREAKS) {
        let (r, c) = Rig::up(seed, "raised", &[]);
        run(&c, "M140 S40").unwrap();
        let lines = |on: &str| {
            let mut v = vec![on.to_string()];
            v.extend((11..60).map(|x| format!("G1 X{x} F600")));
            v
        };
        broken_off(&r, &c, how, lines("M104 S60"));
        let kept = how == Break::Aborted;
        let d = c.state().unwrap();
        assert_eq!(target(&d, "hotend"), if kept { 60.0 } else { 0.0 });
        assert_eq!(target(&d, "bed"), 40.0, "not raised by the session");
        let said = log(&c)
            .iter()
            .any(|l| l.contains("heater hotend turned off"));
        assert_eq!(said, !kept);
    }
    let (r, c) = Rig::up(36, "raised-since", &[]);
    let own = r.client();
    let s = open(&own);
    own.call(in_session(s, gcode("M104 S60"))).unwrap();
    own.call(in_session(s, gcode("M140 S40"))).unwrap();
    own.call(in_session(s, idle())).unwrap();
    c.call(set_target("hotend", 70.0)).unwrap();
    drop(own);
    run(&c, "M114").unwrap();
    let d = c.state().unwrap();
    assert_eq!((target(&d, "hotend"), target(&d, "bed")), (70.0, 0.0));
    // A person who sets the same target makes it theirs, until the session
    // sets it again.
    for again in [false, true] {
        let own = r.client();
        let s = open(&own);
        own.call(in_session(s, gcode("M140 S40"))).unwrap();
        own.call(in_session(s, idle())).unwrap();
        r.clock.sleep(Duration::from_millis(100));
        c.call(set_target("bed", 40.0)).unwrap();
        if again {
            r.clock.sleep(Duration::from_millis(100));
            own.call(in_session(s, gcode("M140 S40"))).unwrap();
            own.call(in_session(s, idle())).unwrap();
        }
        drop(own);
        run(&c, "M114").unwrap();
        let bed = target(&c.state().unwrap(), "bed");
        assert_eq!(bed, if again { 0.0 } else { 40.0 });
        run(&c, "M140 S0").unwrap();
    }
    // Beside the session, and lowered again but not off.
    let own = r.client();
    let s = open(&own);
    own.call(set_target("bed", 50.0)).unwrap();
    own.call(set_target("bed", 45.0)).unwrap();
    own.call(set_target("hotend", 65.0)).unwrap();
    own.call(in_session(s, idle())).unwrap();
    drop(own);
    run(&c, "M114").unwrap();
    let d = c.state().unwrap();
    assert_eq!((target(&d, "hotend"), target(&d, "bed")), (65.0, 0.0));
    // A session that ends well keeps its targets.
    let s = open(&c);
    c.call(in_session(s, gcode("M140 S40"))).unwrap();
    c.call(close(s)).unwrap();
    assert_eq!(target(&c.state().unwrap(), "bed"), 40.0);
}

/// The host dies in a heat wait: the wait goes on, but its heater does not
/// stay on behind it.
#[test]
fn a_host_that_dies_in_a_heat_wait_leaves_no_heater_on() {
    let (r, c) = Rig::up(37, "heat", &[]);
    r.host("tune", |h, _| {
        let s = h.session;
        h.ask(&in_session(s, gcode("M109 S60")));
        h.sleep(2.0);
        h.die()
    });
    let e = c
        .call_within(line("TUNE"), Duration::from_secs(600))
        .unwrap_err();
    assert!(e.message.contains("exited"), "{e:?}");
    assert_eq!(hotend(&c), 0.0);
}

/// An arc and a long extruding move stop like short moves: the abort, a
/// dead host and a client that left end them within their next piece.
#[test]
fn an_arc_and_a_long_extrusion_are_stopped_part_way() {
    for (seed, how) in (40..).zip(BREAKS) {
        let (r, c) = Rig::up(seed, "arc", &[]);
        run(&c, "M109 S200").unwrap();
        run(&c, "M83").unwrap();
        for (l, long_s) in [
            ("G2 X100 Y100 I40 J0 F120", 125.0),
            ("G1 X180 E20 F60", 80.0),
        ] {
            run(&c, "G1 X100 Y100 F6000").unwrap();
            run(&c, "M400").unwrap();
            let t = match how {
                Break::HostDies => {
                    r.host("tune", move |h, _| {
                        let s = h.session;
                        h.ask(&in_session(s, gcode(l)));
                        h.sleep(5.0);
                        h.die()
                    });
                    let t = r.clock.now() + Duration::from_secs(5);
                    run(&c, "TUNE").unwrap_err();
                    t
                }
                Break::Leaves | Break::Aborted => {
                    let own = r.client();
                    let s = open(&own);
                    own.send(in_session(s, gcode(l)));
                    r.clock.sleep(Duration::from_secs(5));
                    let t = r.clock.now();
                    if how == Break::Aborted {
                        abort(&c);
                    }
                    drop(own);
                    run(&c, "M114").unwrap();
                    t
                }
            };
            let took = r.clock.now().saturating_duration_since(t).as_secs_f64();
            assert!(took < 6.0, "{how:?} {l}: {took} s of {long_s}");
            assert!(r.idle());
            let d = c.state().unwrap();
            assert_eq!(d.machine.as_ref().unwrap().state, "ready", "{how:?} {l}");
        }
    }
}

/// A long extruding move in pieces ends where one move does, as a line and
/// as a `move`, and one that cannot be made is refused as a whole.
#[test]
fn a_move_in_pieces_is_the_same_move() {
    let (r, c) = Rig::up(43, "pieces", &[]);
    run(&c, "M109 S200").unwrap();
    run(&c, "M83").unwrap();
    let at = |c: &LocalClient| {
        let p = position(c).queued;
        (p.x.unwrap(), p.e)
    };
    let e0 = at(&c).1;
    let s = open(&c);
    let before = r.runs();
    c.call(in_session(s, gcode("G1 X60 E5 F600"))).unwrap();
    c.call(in_session(s, gcode("G1 X61 E0.1"))).unwrap();
    let far = c.call(in_session(s, gcode("G1 X9999 E50"))).unwrap_err();
    assert_eq!(far.code, ErrorCode::Refused);
    let (x, e) = at(&c);
    assert!((x - 61.0).abs() < 1e-9 && (e - e0 - 5.1).abs() < 1e-9);
    let step = SessionCallParams {
        move_to: Some(kiseki_api::ext::SessionMove {
            x: Some(100.0),
            e: Some(e + 4.0),
            feed: 10.0,
            ..Default::default()
        }),
        ..Default::default()
    };
    c.call(in_session(s, step)).unwrap();
    c.call(close(s)).unwrap();
    assert_eq!(at(&c), (100.0, e + 4.0));
    assert_eq!(r.runs() - before, 1, "no stop between the pieces");
}

/// `G91` and `M83` of a session end with it, however it ends.
#[test]
fn the_modes_of_a_session_end_with_it() {
    let files = [("p.gcode", "G90\nG1 X50 F6000\nTUNE\nG1 X60\nM400\n")];
    let (r, c) = Rig::up(44, "modes", &files);
    r.host("tune", |h, p| {
        h.gcode("G91").unwrap();
        h.gcode("M83").unwrap();
        if p.params["N"] == json!(1) {
            return h.die();
        }
        Ok(Vec::new())
    });
    c.call(Call::JobStart(JobStartParams {
        file: "p.gcode".into(),
        run: None,
    }))
    .unwrap();
    let d = c
        .wait_state(Duration::from_secs(60), |d| d.last_job.is_some())
        .unwrap();
    assert_eq!(d.last_job.unwrap().status.state, "done");
    assert_eq!(position(&c).queued.x, Some(60.0));
    // On the console.
    run(&c, "TUNE").unwrap();
    run(&c, "G1 X50 F6000").unwrap();
    assert_eq!(position(&c).queued.x, Some(50.0));
    run(&c, "TUNE N=1").unwrap_err();
    run(&c, "G1 X40").unwrap();
    assert_eq!(position(&c).queued.x, Some(40.0));
    // A client's own.
    for leaves in [false, true] {
        let own = r.client();
        let s = open(&own);
        own.call(in_session(s, gcode("G91"))).unwrap();
        if !leaves {
            own.call(close(s)).unwrap();
        }
        drop(own);
        run(&c, "G1 X30").unwrap();
        assert_eq!(position(&c).queued.x, Some(30.0), "{leaves}");
    }
}

/// A command that raises the hotend and then yields without a timer until
/// its session is cancelled.
fn says_nothing(r: &Rig) {
    r.host("tune", |h, _| {
        h.gcode("M104 S60").map_err(|e| e.message)?;
        while !h.is_cancelled() && h.wait() {}
        Err("cancelled".into())
    });
}

/// A plugin's command that says nothing for 300 s is broken off, with the
/// heaters it raised off.
#[test]
fn a_silent_command_is_broken_off() {
    let (r, c) = Rig::up(45, "silent", &[]);
    says_nothing(&r);
    let t = r.clock.now();
    let e = c
        .call_within(line("TUNE"), Duration::from_secs(400))
        .unwrap_err();
    assert!(e.message.contains("sent nothing for 300 s"), "{e:?}");
    let took = r.clock.elapsed(t).as_secs_f64();
    assert!((300.0..305.0).contains(&took), "{took}");
    assert_eq!(hotend(&c), 0.0);
}

/// So is a client's session: what waits behind it goes on.
#[test]
fn a_silent_client_loses_its_session() {
    let (r, c) = Rig::up(56, "silent-client", &[]);
    let own = r.client();
    let s = open(&own);
    own.call(in_session(s, gcode("M104 S60"))).unwrap();
    let t = r.clock.now();
    c.call_within(line("M114"), Duration::from_secs(400))
        .unwrap();
    let took = r.clock.elapsed(t).as_secs_f64();
    assert!((299.0..305.0).contains(&took), "{took}");
    assert_eq!(hotend(&c), 0.0);
    let e = own.call(in_session(s, idle())).unwrap_err();
    assert!(e.message.contains("sent nothing for 300 s"), "{e:?}");
}

/// In a job the job fails, and its heaters go off.
#[test]
fn a_silent_command_fails_its_job() {
    let (r, c) = Rig::up(57, "silent-job", &[("p.gcode", "M140 S40\nTUNE\n")]);
    says_nothing(&r);
    c.call(Call::JobStart(JobStartParams {
        file: "p.gcode".into(),
        run: None,
    }))
    .unwrap();
    let d = c
        .wait_state(Duration::from_secs(400), |d| d.last_job.is_some())
        .expect("the job ends");
    let j = &d.last_job.as_ref().unwrap().status;
    assert_eq!(j.state, "failed");
    assert!(format!("{j:?}").contains("sent nothing"), "{j:?}");
    assert_eq!(target(&d, "hotend") + target(&d, "bed"), 0.0);
}

/// A command that sleeps on a timer is not silent.
#[test]
fn a_command_that_sleeps_is_not_silent() {
    let (r, c) = Rig::up(58, "sleeps", &[]);
    r.host("tune", |h, _| {
        h.sleep(320.0);
        Ok(vec!["back".into()])
    });
    let v = c.call_within(line("TUNE"), Duration::from_secs(400));
    assert_eq!(output(v.unwrap()), ["back"]);
}

/// Nor is one whose motion (here a dwell) is still queued.
#[test]
fn a_command_with_motion_queued_is_not_silent() {
    let (r, c) = Rig::up(59, "runs-long", &[]);
    r.host("tune", |h, _| {
        h.gcode("G4 P320000").map_err(|e| e.message)?;
        Ok(vec!["back".into()])
    });
    let v = c.call_within(line("TUNE"), Duration::from_secs(400));
    assert_eq!(output(v.unwrap()), ["back"]);
}

/// An answer that is not understood fails its command.
#[test]
fn a_malformed_answer_fails_the_command() {
    let (r, c) = Rig::up(46, "malformed", &[]);
    r.host("tune", |h, p| {
        let s = h.session;
        // One for no command of its own is nothing.
        h.raw(&format!(
            r#"{{"id":{},"result":{{"output":["x"]}}}}"#,
            s + 1
        ));
        h.raw(&match p.params["N"].as_i64() {
            Some(1) => format!(r#"{{"id":{s},"result":{{}},"error":"text"}}"#),
            Some(2) => format!(r#"{{"id":{s},"result":{{"output":5}}}}"#),
            _ => format!(r#"{{"id":{s},"output":[]}}"#),
        });
        Ok(Vec::new())
    });
    for n in 1..=3 {
        let e = run(&c, &format!("TUNE N={n}")).unwrap_err();
        assert!(e.message.contains("not understood"), "{n}: {e:?}");
    }
}

/// Position reads never cost another client its heater-off, and wait
/// apart; a client has a bound of its own.
#[test]
fn position_reads_do_not_refuse_an_action() {
    let (r, c) = Rig::up(47, "reads", &[]);
    run(&c, "M104 S60").unwrap();
    let homing = c.send(Call::MachineHome(HomeParams { axes: Vec::new() }));
    r.clock.sleep(Duration::from_millis(500));
    let poll = r.client();
    let reads: Vec<u64> = (0..20).map(|_| poll.send(Call::MotionPosition)).collect();
    c.call_within(set_target("hotend", 0.0), Duration::from_secs(120))
        .unwrap();
    assert_eq!(hotend(&c), 0.0);
    c.wait(Some(homing), Duration::from_secs(120)).unwrap();
    let busy = reads
        .into_iter()
        .filter(|id| {
            let r = poll.wait(Some(*id), Duration::from_secs(5)).unwrap();
            matches!(r.into_result(), Err(e) if e.code == ErrorCode::Busy)
        })
        .count();
    assert!((3..=4).contains(&busy), "{busy} of 20 refused");
}

/// A job does not get behind a session that waits for its turn; one queued
/// before a plugin command's end does not take the abort away.
#[test]
fn a_job_in_the_queue_does_not_block_the_abort() {
    let files = [("p.gcode", "G1 X20 F6000\n")];
    let (r, c) = Rig::up(48, "job-queue", &files);
    let other = r.client();
    let start = || {
        Call::JobStart(JobStartParams {
            file: "p.gcode".into(),
            run: None,
        })
    };
    other.send(line("G4 P3000"));
    r.clock.sleep(Duration::from_millis(500));
    let opened = c.send(Call::SessionOpen);
    let e = other.call(start()).unwrap_err();
    assert!(e.message.contains("a session waits to be opened"), "{e:?}");
    c.wait(Some(opened), Duration::from_secs(10)).unwrap();
    assert_eq!(abort(&other).effect, AbortEffect::Signalled);
    run(&c, "M114").unwrap();
    // Behind a plugin command on the console.
    r.host("tune", |h, _| {
        h.sleep(1e6);
        Err("cancelled".into())
    });
    let cmd = c.send(line("TUNE"));
    r.clock.sleep(Duration::from_secs(1));
    let job = other.send(start());
    r.clock.sleep(Duration::from_secs(1));
    assert!(!other.answered(job));
    assert_eq!(abort(&other).effect, AbortEffect::Signalled);
    let a = c.wait(Some(cmd), Duration::from_secs(5)).unwrap();
    assert_eq!(a.into_result().unwrap_err().code, ErrorCode::Cancelled);
    // The job goes with it: nothing moves after an abort.
    let a = other.wait(Some(job), Duration::from_secs(1)).unwrap();
    let e = a.into_result().unwrap_err();
    assert_eq!(e.code, ErrorCode::Cancelled);
    assert!(e.message.contains("machine.abort"), "{e:?}");
    let l = log(&c).join("\n");
    assert!(l.contains("the job waiting to start was dropped"), "{l}");
    r.clock.sleep(Duration::from_secs(5));
    let d = c.state().unwrap();
    assert_eq!((d.summary, d.last_job.is_some()), (Summary::Idle, false));
    assert_eq!(position(&c).live.x.map(f64::round), Some(10.0));
    // The next one starts as ever.
    c.call(start()).unwrap();
    let d = c
        .wait_state(Duration::from_secs(60), |d| d.last_job.is_some())
        .unwrap();
    assert_eq!(d.last_job.unwrap().status.state, "done");
}

/// A job that is starting is not the abort's: refused, and the job runs.
#[test]
fn an_abort_while_a_job_starts_is_refused() {
    let files = [("p.gcode", "G1 X20 F6000\nM400\n")];
    let (r, c) = Rig::up(61, "job-starts", &files);
    let h = r.daemon.as_ref().unwrap().handle();
    let other = r.client();
    h.pause_command_at(Some("job.start"));
    let job = other.send(Call::JobStart(JobStartParams {
        file: "p.gcode".into(),
        run: None,
    }));
    for _ in 0..3 {
        r.clock.sleep(Duration::from_millis(50));
        let e = c.call(Call::MachineAbort).unwrap_err();
        assert_eq!(e.code, ErrorCode::State);
        assert!(e.message.contains("job.cancel ends a job"), "{e:?}");
    }
    h.pause_command_at(None);
    let a = other.wait(Some(job), Duration::from_secs(10)).unwrap();
    a.into_result().unwrap();
    let d = c
        .wait_state(Duration::from_secs(60), |d| d.last_job.is_some())
        .unwrap();
    assert_eq!(d.last_job.unwrap().status.state, "done");
    assert_eq!(d.machine.unwrap().state, "ready");
}

/// Motion and a heater-off queued before a plugin command are not lost with
/// its session: they run out before it opens, in a batch, a macro and a
/// file, whether the host dies or a person aborts.
#[test]
fn what_was_queued_before_a_command_is_not_lost_with_it() {
    let lines = ["G1 X30 F600", "G1 X50", "M104 S0", "TUNE N=1"];
    let text = lines.join("\n");
    let mut seed = 62;
    for by in ["batch", "macro", "file"] {
        for dies in [true, false] {
            seed += 1;
            let (r, c) = Rig::up(seed, "before", &[("p.gcode", &text)]);
            r.host("tune", move |h, _| {
                let p: MotionPositionResult =
                    serde_json::from_value(h.call(Call::MotionPosition).unwrap()).unwrap();
                h.log(&format!("open at {:.1}", p.live.x.unwrap()));
                if dies {
                    return h.die();
                }
                while !h.is_cancelled() && h.wait() {}
                Err("cancelled".into())
            });
            run(&c, "M104 S60").unwrap();
            let id = c.send(match by {
                "batch" => Call::GcodeBatch(kiseki_api::GcodeBatchParams {
                    lines: lines.map(String::from).to_vec(),
                    stats: false,
                }),
                "macro" => line("PARK"),
                _ => Call::JobStart(JobStartParams {
                    file: "p.gcode".into(),
                    run: None,
                }),
            });
            let opened = || log(&c).iter().any(|l| l.contains("open at"));
            for _ in 0..200 {
                if opened() {
                    break;
                }
                r.clock.sleep(Duration::from_millis(50));
            }
            let l = log(&c).join("\n");
            assert!(l.contains("open at 50.0"), "{by}, dies {dies}: {l}");
            if !dies {
                // A person ends a job with its cancel.
                match by {
                    "file" => drop(c.call(Call::JobCancel).unwrap()),
                    _ => assert_eq!(abort(&c).effect, AbortEffect::Signalled),
                }
            }
            c.wait(Some(id), Duration::from_secs(20)).unwrap();
            let d = c
                .wait_state(Duration::from_secs(20), |d| d.summary == Summary::Idle)
                .unwrap();
            assert_eq!(target(&d, "hotend"), 0.0, "{by}, dies {dies}");
            assert_eq!(position(&c).live.x.map(f64::round), Some(50.0));
        }
    }
}

/// Whoever ends a session and then leaves has ended it well: the motion
/// runs out and the heaters keep their targets.
#[test]
fn leaving_after_the_end_is_a_normal_end() {
    let (r, c) = Rig::up(70, "end-leave", &[]);
    let own = r.client();
    let s = open(&own);
    own.call(in_session(s, gcode("M104 S60"))).unwrap();
    for x in 11..40 {
        own.call(in_session(s, move_x(f64::from(x), 20.0))).unwrap();
    }
    own.send(close(s));
    drop(own);
    run(&c, "M114").unwrap();
    assert_eq!(position(&c).live.x.map(f64::round), Some(39.0));
    assert_eq!(hotend(&c), 60.0);
    // A host that exits right behind its answer.
    r.host("tune", |h, _| {
        h.gcode("M140 S40").unwrap();
        for x in 0..20 {
            h.x(40.0 + f64::from(x), 20.0).unwrap();
        }
        h.leave = true;
        Ok(vec!["bye".into()])
    });
    assert_eq!(run(&c, "TUNE").unwrap(), ["bye"]);
    assert_eq!(position(&c).live.x.map(f64::round), Some(59.0));
    let d = c.state().unwrap();
    assert_eq!((target(&d, "hotend"), target(&d, "bed")), (60.0, 40.0));
    assert!(run(&c, "TUNE").unwrap_err().message.contains("not running"));
}

/// The pieces of an extruding move follow the limits in force.
#[test]
fn a_slowed_extrusion_is_stopped_part_way() {
    for (seed, limit) in [
        (71, "SET_VELOCITY_LIMIT VELOCITY=2"),
        (72, "SET_VELOCITY_LIMIT ACCEL=5"),
    ] {
        let (r, c) = Rig::up(seed, "slowed", &[]);
        run(&c, "M109 S200").unwrap();
        run(&c, "M83").unwrap();
        let s = open(&c);
        c.call(in_session(s, gcode(limit))).unwrap();
        c.send(in_session(s, gcode("G1 X180 E5 F6000")));
        r.clock.sleep(Duration::from_secs(2));
        let t = r.clock.now();
        abort(&c);
        run(&c, "M114").unwrap();
        let took = r.clock.elapsed(t).as_secs_f64();
        assert!(took < 6.0, "{limit}: {took} s");
        assert_eq!(c.state().unwrap().machine.unwrap().state, "ready");
    }
}

/// Of the calls sent ahead, those behind a refused one do not run,
/// whatever refused it; the next one sent after its answer does.
#[test]
fn calls_sent_before_a_refusal_are_cancelled() {
    let (_r, c) = Rig::up(49, "pipeline", &[]);
    let s = open(&c);
    for bad in [
        move_x(1e4, 50.0),
        SessionCallParams::default(),
        gcode("G1 Xx"),
    ] {
        c.call(in_session(s, move_x(20.0, 50.0))).unwrap();
        let a = c.send(in_session(s, bad.clone()));
        let b = c.send(in_session(s, move_x(100.0, 50.0)));
        let code = |id| {
            let r = c.wait(Some(id), Duration::from_secs(5)).unwrap();
            r.into_result().unwrap_err().code
        };
        assert!(
            matches!(code(a), ErrorCode::Refused | ErrorCode::BadRequest),
            "{bad:?}"
        );
        assert_eq!(code(b), ErrorCode::Cancelled, "{bad:?}");
        assert_eq!(position(&c).queued.x, Some(20.0), "{bad:?}");
    }
    // Text that is no request the API knows.
    let text = |id: u64, op: &str| {
        c.send_text(&format!(
            r#"{{"id":{id},"method":"session.call","params":{{"session":{s},{op}}}}}"#
        ));
    };
    text(9001, r#""move":{"x":"far","feed":50}"#);
    text(9002, r#""move":{"x":100,"feed":50}"#);
    let code = |id| {
        let r = c.wait(Some(id), Duration::from_secs(5)).unwrap();
        r.into_result().unwrap_err().code
    };
    assert_eq!(code(9001), ErrorCode::BadRequest);
    assert_eq!(code(9002), ErrorCode::Cancelled);
    // The close behind a refusal still closes.
    let a = c.send(in_session(s, move_x(1e4, 50.0)));
    c.call(close(s)).unwrap();
    assert!(c.answered(a));
    assert_eq!(position(&c).queued.x, Some(20.0));
}

/// A word that `needs` does not name is not reached through a line.
#[test]
fn a_line_that_does_what_another_word_names_is_refused() {
    let (r, c) = Rig::up(50, "words", &[]);
    r.host("tune", |h, _| {
        for (l, w) in [
            (
                "SET_TMC_FIELD STEPPER=stepper-x FIELD=toff VALUE=3",
                "driver-write",
            ),
            ("M999", "not open to plugins"),
        ] {
            let e = h.gcode(l).unwrap_err();
            assert_eq!(e.code, ErrorCode::Forbidden, "{l}");
            assert!(e.message.contains(w), "{}", e.message);
            let batch = Call::GcodeBatch(kiseki_api::GcodeBatchParams {
                lines: vec!["M114".into(), l.into()],
                stats: false,
            });
            for call in [line(l), batch] {
                assert_eq!(h.call(call).unwrap_err().code, ErrorCode::Forbidden, "{l}");
            }
        }
        h.gcode("M114").map_err(|e| e.message)
    });
    run(&c, "TUNE").unwrap();
}

/// A reload whose only change is where a node stands keeps the host.
#[test]
fn a_plugin_node_that_moves_keeps_its_host() {
    let (r, c) = Rig::up(51, "moved", &[]);
    r.host("tune", |_, _| Ok(vec!["hi".into()]));
    for p in &mut r.next.lock().unwrap().plugins {
        p.origin.line += 1;
        for c in &mut p.manifest.commands {
            c.origin.line += 1;
        }
    }
    c.call(Call::ConfigReload).unwrap();
    r.clock.sleep(Duration::from_millis(100));
    assert_eq!(run(&c, "TUNE").unwrap(), ["hi"]);
}

/// What a session did is in the console log and the event log.
#[test]
fn a_session_leaves_a_trace() {
    let (r, c) = Rig::up(52, "trace", &[]);
    let w = r.client();
    w.call(Call::Subscribe(kiseki_api::TopicsParams {
        topics: vec![kiseki_api::Topic::Console],
    }))
    .unwrap();
    let s = open(&c);
    for op in [
        gcode("M104 S50"),
        move_x(20.0, 50.0),
        gcode("G1 X30 F3000"),
        idle(),
    ] {
        c.call(in_session(s, op)).unwrap();
    }
    c.call(in_session(s, move_x(1e4, 50.0))).unwrap_err();
    c.call(close(s)).unwrap();
    let console: Vec<(String, bool)> = w
        .take_notifications()
        .into_iter()
        .filter_map(|n| match n {
            kiseki_api::Notification::Console(e) => Some((e.line, e.error.is_some())),
            _ => None,
        })
        .collect();
    let has = |t: &str, failed: bool| console.iter().any(|(l, e)| l.contains(t) && *e == failed);
    assert!(has("M104 S50", false), "{console:?}");
    assert!(has("session.call move", true), "{console:?}");
    assert!(!has("G1 X30", false), "a move is only counted: {console:?}");
    let l = log(&c).join("\n");
    assert!(
        l.contains(&format!("session {s} over: 3 moves, 2 other calls")),
        "{l}"
    );
}

/// What a host may not send: a binary message is refused, one too large
/// ends it.
#[test]
fn a_host_message_has_a_kind_and_a_size() {
    let (r, c) = Rig::up(53, "size", &[]);
    r.host("tune", |h, p| {
        if p.params["N"] == json!(1) {
            h.raw(&" ".repeat(kiseki_printer::MAX_HOST_MESSAGE + 1));
        } else {
            h.binary(vec![0; 16]);
        }
        h.x(20.0, 100.0).map_err(|e| e.message)?;
        Ok(vec!["on".into()])
    });
    assert_eq!(run(&c, "TUNE").unwrap(), ["on"]);
    let e = run(&c, "TUNE N=1").unwrap_err();
    assert!(e.message.contains("it sent a message of"), "{e:?}");
}

/// `machine.abort` while a session homes: the homing ends as on the
/// console, with a fault, the heaters off and the session over.
#[test]
fn abort_in_a_homing_of_a_session_faults() {
    let (r, c) = Rig::up(54, "abort-home", &[]);
    let s = open(&c);
    c.call(in_session(s, gcode("M104 S60"))).unwrap();
    let id = c.send(in_session(s, home(&["x"])));
    r.clock.sleep(Duration::from_millis(500));
    assert_eq!(abort(&c).effect, AbortEffect::Signalled);
    assert!(c.wait(Some(id), Duration::from_secs(10)).is_some());
    let d = c
        .wait_state(Duration::from_secs(5), |d| d.summary == Summary::Faulted)
        .expect("faulted");
    assert_eq!(target(&d, "hotend"), 0.0);
    let e = c.call(in_session(s, idle())).unwrap_err();
    assert_eq!(e.code, ErrorCode::State);
}

/// A shutdown stops the motion of a session as planned: the move under way
/// is finished (a halt stops within it), the rest is dropped.
#[test]
fn a_shutdown_in_a_session_is_a_planned_stop() {
    let (r, c) = Rig::up(55, "shutdown", &[]);
    let s = open(&c);
    for x in 11..60 {
        c.send(in_session(s, move_x(f64::from(x), 5.0)));
    }
    r.clock.sleep(Duration::from_millis(3300));
    let (sim, clock) = (r.sim.clone(), r.clock.clone());
    let path = clock.spawn("watch-x", {
        let clock = clock.clone();
        move || {
            let mut path = Vec::new();
            // Until the simulator is gone with the daemon; its lock is not
            // held over the sleep.
            for _ in 0..10_000 {
                let x = sim.lock().unwrap().as_ref().map(|p| p.toolhead()[0]);
                let Some(x) = x else { break };
                path.push(x);
                clock.sleep(Duration::from_millis(5));
            }
            path
        }
    });
    drop(r);
    let path = path.unwrap().join().unwrap();
    let (from, to) = (path[0], path[path.len() - 1]);
    assert!(to > from + 0.1 && to < from + 4.0, "{from} to {to}");
    assert!((to - to.round()).abs() < 0.02, "{from} to {to}");
}

/// A thermal fault in mid-session: the call under way fails as a fault, the
/// session is over, the heaters are off.
#[test]
fn a_thermal_fault_ends_a_session() {
    let (r, c) = Rig::up(60, "thermal", &[]);
    let s = open(&c);
    c.call(in_session(s, gcode("M104 S60"))).unwrap();
    c.call(in_session(s, gcode("G4 P60000"))).unwrap();
    let id = c.send(in_session(s, idle()));
    r.clock.sleep(Duration::from_secs(2));
    let sensor = {
        let cfg = r.next.lock().unwrap();
        let h = cfg.heaters.iter().find(|h| h.name == "hotend").unwrap();
        usize::from(h.sensor.index)
    };
    let th = {
        let g = r.sim.lock().unwrap();
        g.as_ref().unwrap().device(0).thermal()
    };
    th.lock().unwrap().channel_fault[sensor] = Some(kiseki_sim::ChannelFault::Short);
    let e = c
        .wait(Some(id), Duration::from_secs(20))
        .expect("answered")
        .into_result()
        .unwrap_err();
    assert!(
        matches!(e.code, ErrorCode::Fault | ErrorCode::Cancelled),
        "{e:?}"
    );
    let d = c.state().unwrap();
    assert_eq!(d.summary, Summary::Faulted);
    assert_eq!(target(&d, "hotend"), 0.0);
    let e = c.call(in_session(s, idle())).unwrap_err();
    assert_eq!(e.code, ErrorCode::State);
}
