// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The client and the console against an in-process `ks-printer` on
//! the simulated Ender 3, in virtual time (a `LocalClient` as the
//! transport).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use crate::client::{self, Conn, EXIT_FAILED, EXIT_OK, Res};
use crate::console::{self, Input, Inputs};
use crate::test_support::Local;
use kiseki_api::{Call, GcodeRunParams, text};
use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_machine::sim::SimOptions;
use kiseki_printer::{Daemon, DaemonOptions, LocalClient};
use kiseki_time::Clock;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

static DIRS: AtomicU32 = AtomicU32::new(0);

struct Rig {
    clock: Clock,
    daemon: Option<Daemon>,
    dir: PathBuf,
}

impl Drop for Rig {
    fn drop(&mut self) {
        if let Some(d) = self.daemon.take() {
            d.shutdown();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

impl Rig {
    fn up(seed: u64) -> Rig {
        let cfg = kiseki_machine::sim::with_model_calibration(
            PrinterConfig::load(
                root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"),
                &LoadOptions::default(),
            )
            .unwrap(),
        );
        Self::up_with(seed, cfg, [100.0, 100.0, 10.0])
    }

    fn up_with(seed: u64, mut cfg: PrinterConfig, start: [f64; 3]) -> Rig {
        let dir = std::env::temp_dir().join(format!(
            "kiseki-cli-client-{}-{}",
            std::process::id(),
            DIRS.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // A calibration here never writes beside the example config.
        cfg.saved_data = dir.join("saved-data.kdl");
        let clock = kiseki_time::World::new(seed);
        let (source, _sim) = kiseki_printer::sim_source(SimOptions {
            clock: Some(clock.clone()),
            seed,
            start: Some(start),
            ..SimOptions::default()
        });
        let opts = DaemonOptions::new("ender3-skr-mini-test-fixture", Ok(cfg), source, &dir);
        let daemon = Daemon::spawn(&clock, opts).unwrap();
        let r = Rig {
            clock,
            daemon: Some(daemon),
            dir,
        };
        let c = r.local();
        let d = c
            .wait_state(Duration::from_secs(30), |d| {
                d.summary != kiseki_api::Summary::Connecting
            })
            .unwrap();
        assert_eq!(d.summary, kiseki_api::Summary::Idle, "{d:?}");
        r
    }

    fn local(&self) -> LocalClient {
        self.daemon.as_ref().unwrap().handle().client()
    }

    fn conn(&self) -> Conn {
        let c = self.local();
        assert!(c.hello().is_some());
        Conn::new(Box::new(Local::with_hello(c))).unwrap()
    }

    /// One command: (result, output).
    fn run(&self, c: &mut Conn, words: &[&str]) -> (Res<u8>, String) {
        let mut out = Vec::new();
        let r = client::command(c, words, &mut out, false);
        (r, String::from_utf8(out).unwrap())
    }

    /// A console session with timed inputs (each at its offset from the
    /// start, in virtual time): (exit, output, virtual seconds taken).
    fn console(&self, interactive: bool, script: &[(u64, Input)]) -> (Res<u8>, String, f64) {
        self.console_probe(interactive, script, None)
    }

    /// As `console`, with a probe run once from the input poll at its
    /// offset (so while the session is mid-script).
    fn console_probe(
        &self,
        interactive: bool,
        script: &[(u64, Input)],
        probe: Option<(u64, Box<dyn FnMut()>)>,
    ) -> (Res<u8>, String, f64) {
        let t0 = self.clock.now();
        let inputs = Timed {
            clock: self.clock.clone(),
            t0,
            v: script
                .iter()
                .map(|(ms, i)| (Duration::from_millis(*ms), i.clone()))
                .collect(),
            probe: probe.map(|(ms, f)| (Duration::from_millis(ms), f)),
        };
        let buf: Rc<RefCell<Vec<u8>>> = Rc::new(RefCell::new(Vec::new()));
        let r = console::run(self.conn(), Box::new(inputs), buf.clone(), interactive);
        let took = self.clock.elapsed(t0).as_secs_f64();
        let out = String::from_utf8(buf.borrow().clone()).unwrap();
        (r, out, took)
    }
}

/// Inputs that appear at their time.
struct Timed {
    clock: Clock,
    t0: std::time::Instant,
    v: VecDeque<(Duration, Input)>,
    probe: Option<(Duration, Box<dyn FnMut()>)>,
}

impl Inputs for Timed {
    fn poll(&mut self) -> Option<Input> {
        if self
            .probe
            .as_ref()
            .is_some_and(|(at, _)| self.clock.now() >= self.t0 + *at)
            && let Some((_, mut f)) = self.probe.take()
        {
            f();
        }
        let (at, _) = self.v.front()?;
        if self.clock.now() >= self.t0 + *at {
            return self.v.pop_front().map(|x| x.1);
        }
        None
    }
}

fn line(s: &str) -> Input {
    Input::Line(s.into())
}

#[test]
fn the_batch_limit_is_the_daemons() {
    assert_eq!(
        client::DAEMON_MAX_REQUEST,
        kiseki_printer::server::MAX_REQUEST
    );
}

#[test]
fn commands_map_to_requests_and_render() {
    let r = Rig::up(1);
    let mut c = r.conn();
    let (res, out) = r.run(&mut c, &["status"]);
    assert_eq!(res, Ok(EXIT_OK));
    assert!(
        out.starts_with("printer ender3-skr-mini-test-fixture: idle\n"),
        "{out}"
    );
    assert!(out.contains("heater hotend: "), "{out}");
    assert!(out.contains("neopixel strip: 10 LEDs"), "{out}");
    let (res, out) = r.run(&mut c, &["temps"]);
    assert_eq!(res, Ok(EXIT_OK));
    assert!(out.starts_with("heater hotend: "), "{out}");
    let (res, out) = r.run(&mut c, &["endstops"]);
    assert_eq!(res, Ok(EXIT_OK));
    assert!(out.contains("endstop X (main:X-STOP"), "{out}");
    let (res, out) = r.run(&mut c, &["mesh"]);
    assert_eq!((res, out.as_str()), (Ok(EXIT_OK), "no bed mesh\n"));
    // The motors are released: homing turns them on first.
    let (res, out) = r.run(&mut c, &["home"]);
    assert_eq!(res, Ok(EXIT_OK), "{out}");
    assert_eq!(out, "machine ready (motors enabled)\n");
    let (res, out) = r.run(&mut c, &["gcode", "G1", "X20", "F6000"]);
    assert_eq!(res, Ok(EXIT_OK), "{out}");
    let (_, out) = r.run(&mut c, &["gcode", "M114"]);
    assert!(out.starts_with("X:20.0000 "), "{out}");
    // A batch with statistics.
    let f = r.dir.join("b.gcode");
    std::fs::write(&f, "G1 X40 F6000\nG1 Y40\n; comment\nG4 P10\n").unwrap();
    let fs = f.to_str().unwrap();
    let (res, out) = r.run(&mut c, &["batch", fs, "--stats"]);
    assert_eq!(res, Ok(EXIT_OK), "{out}");
    assert!(out.contains("4 lines ok; machine ready"), "{out}");
    assert!(out.contains("motion: 2 moves"), "{out}");
    std::fs::write(&f, "G1 X50\nFOO\nG1 X60\n").unwrap();
    let (res, _) = r.run(&mut c, &["batch", fs]);
    let e = res.unwrap_err();
    assert_eq!(e.code, EXIT_FAILED);
    assert!(e.msg.starts_with("line 2 `FOO`: "), "{e}");
    // A batch over the daemon's request limit is refused before it is
    // sent (exit 1, not a lost connection), and the connection still
    // answers (review finding 8).
    std::fs::write(
        &f,
        "G1 X50 F6000 ; padding padding padding\n".repeat(40_000),
    )
    .unwrap();
    let (res, _) = r.run(&mut c, &["batch", fs]);
    let e = res.unwrap_err();
    assert_eq!(e.code, EXIT_FAILED);
    assert!(e.msg.contains("over the daemon's limit"), "{e}");
    let (res, out) = r.run(&mut c, &["gcode", "M114"]);
    assert_eq!(res, Ok(EXIT_OK), "{out}");
    // Usage errors.
    for bad in [
        &["probe-at", "1"][..],
        &["heater", "calibrate", "hotend"],
        &["heater", "calibrate", "hotend", "-5"],
        &["heater", "calibrate", "hotend", "200", "part", "--pid"],
        &["batch"],
        &["mesh", "eat"],
        &["force-move"],
        &["eddy", "dance"],
    ] {
        assert_eq!(
            r.run(&mut c, bad).0.map_err(|e| e.code),
            Err(client::EXIT_USAGE),
            "{bad:?}"
        );
    }
    let (res, out) = r.run(&mut c, &["log", "--limit", "2"]);
    assert_eq!(res, Ok(EXIT_OK));
    assert_eq!(
        out.lines().filter(|l| l.contains(" info ")).count(),
        2,
        "{out}"
    );
}

#[test]
fn skip_dwell_ends_a_running_dwell() {
    let r = Rig::up(2);
    let mut c = r.conn();
    let (res, out) = r.run(&mut c, &["skip-dwell"]);
    assert_eq!(res, Ok(EXIT_OK));
    assert_eq!(out, "no dwell was being waited out; nothing done\n");
    assert_eq!(r.run(&mut c, &["enable"]).0, Ok(EXIT_OK));
    let other = r.local();
    let id = other.send(Call::GcodeRun(GcodeRunParams {
        line: "G4 S600".into(),
    }));
    r.clock.sleep(Duration::from_secs(1));
    let (res, out) = r.run(&mut c, &["skip-dwell"]);
    assert_eq!(res, Ok(EXIT_OK));
    assert_eq!(out, "dwell ended; the next line runs\n");
    let a = other.wait(Some(id), Duration::from_secs(5)).unwrap();
    assert!(a.into_result().is_ok());
}

#[test]
fn a_script_runs_in_order_and_stops_at_the_first_failure() {
    let r = Rig::up(3);
    let (res, out, _) = r.console(
        false,
        &[
            (0, line("enable")),
            (0, line("home")),
            (0, line("; a comment")),
            (0, line("G1 X10 F6000")),
            (0, line("M114")),
            (0, line("sleep 2")),
            (0, line("temps")),
            (0, line("position")),
            (0, line("status")),
            (0, Input::Eof),
        ],
    );
    assert_eq!(res, Ok(EXIT_FAILED), "{out}");
    assert!(out.contains("X:10.0000 "), "{out}");
    assert!(out.contains("heater hotend:"), "{out}");
    assert!(
        out.contains("error: `position` is not a console word; use M114"),
        "{out}"
    );
    assert!(
        !out.contains("printer ender3"),
        "ran past the failure: {out}"
    );
    assert!(!out.contains("kiseki> "), "{out}");
}

#[test]
fn a_script_ends_at_eof_with_exit_0_and_sleeps_in_order() {
    let r = Rig::up(4);
    let (res, out, took) = r.console(
        false,
        &[
            (0, line("sleep 3")),
            // Not interactive: an immediate word waits for its turn.
            (0, line("skip-dwell")),
            (0, Input::Eof),
        ],
    );
    assert_eq!(res, Ok(EXIT_OK), "{out}");
    assert!(took >= 3.0, "{took}");
    assert!(out.contains("no dwell was being waited out"), "{out}");
}

#[test]
fn ctrl_c_aborts_the_running_line_and_typed_lines_wait() {
    let r = Rig::up(5);
    let (res, out, took) = r.console(
        true,
        &[
            (0, line("enable")),
            (0, line("G4 S600")),
            (20_000, line("temps")),
            (30_000, Input::Interrupt),
            (31_000, line("quit")),
        ],
    );
    assert_eq!(res, Ok(EXIT_OK), "{out}");
    assert!(took < 100.0, "{took} {out}");
    assert!(
        out.starts_with("connected to ender3-skr-mini-test-fixture (idle)"),
        "{out}"
    );
    let abort = out.find("abort requested for gcode.run").expect(&out);
    let cancelled = out.find("error: cancelled").expect(&out);
    let temps = out.find("heater hotend:").expect(&out);
    // The typed line ran after the aborted one.
    assert!(abort < cancelled && cancelled < temps, "{out}");
    assert!(out.contains("kiseki> "), "{out}");
}

#[test]
fn a_signal_ends_a_terminal_console_with_exit_130() {
    // Idle, and while a line runs (nothing is sent to the printer).
    for script in [
        vec![(0, Input::Terminate)],
        vec![
            (0, line("enable")),
            (0, line("G4 S600")),
            (5_000, Input::Terminate),
        ],
    ] {
        let r = Rig::up(21);
        let (res, out, took) = r.console(true, &script);
        let e = res.unwrap_err();
        assert_eq!(e.code, client::EXIT_SIGNALLED, "{out}");
        assert_eq!(e.code, 130);
        assert!(took < 100.0, "{took}");
        assert!(!out.contains("abort requested"), "{out}");
    }
}

/// A session that ends with an error other than a lost connection (here:
/// a signal while a line runs) says every line still queued as not sent
/// (review finding 10 of K-909: they were dropped without a word).
#[test]
fn lines_queued_when_a_session_ends_with_any_error_are_said_as_not_sent() {
    let r = Rig::up(21);
    let (res, out, _) = r.console(
        true,
        &[
            (0, line("enable")),
            (0, line("G4 S600")),
            (1_000, line("M104 S200")),
            (2_000, Input::Terminate),
        ],
    );
    assert_eq!(res.unwrap_err().code, client::EXIT_SIGNALLED, "{out}");
    assert!(
        out.contains("the session ended (terminated by a signal): not sent: M104 S200"),
        "{out}"
    );
    let d = r.local().state().unwrap();
    assert!(d.heaters.iter().all(|h| h.target == 0.0), "{d:?}");
}

#[test]
fn a_typed_stop_is_sent_at_once_while_a_line_runs() {
    for word in ["estop", "M112"] {
        a_stop_ends_the_running_line(word);
    }
}

fn a_stop_ends_the_running_line(word: &str) {
    let r = Rig::up(6);
    let (res, out, took) = r.console(
        true,
        &[
            (0, line("enable")),
            (0, line("G4 S600")),
            (5_000, line(word)),
            (8_000, line("status")),
            (9_000, Input::Eof),
        ],
    );
    assert_eq!(res, Ok(EXIT_OK), "{out}");
    assert!(took < 100.0, "{took} {out}");
    let h = out.find("halted: heaters off").expect(&out);
    let s = out
        .find("printer ender3-skr-mini-test-fixture: ")
        .expect(&out);
    assert!(h < s, "{out}");
    assert!(
        out.contains("\nerror: fault: "),
        "the dwell ended with an error: {out}"
    );
}

#[test]
fn ctrl_c_at_the_prompt_does_nothing_and_events_are_shown() {
    let r = Rig::up(7);
    let (res, out, _) = r.console(
        true,
        &[
            (0, Input::Interrupt),
            (100, line("enable")),
            (100, line("estop")),
            (2_000, line("quit")),
        ],
    );
    assert_eq!(res, Ok(EXIT_OK), "{out}");
    assert!(
        out.contains("(nothing is running: `quit` to leave"),
        "{out}"
    );
    // The estop's event arrives through the event topic.
    assert!(out.contains("[warn] emergency stop requested"), "{out}");
}

/// `heater calibrate` shows its progress events live and ends with the
/// config text.
#[test]
fn heater_calibrate_shows_progress_live() {
    let r = Rig::up(8);
    let mut c = r.conn();
    let (res, out) = r.run(&mut c, &["heater", "calibrate", "bed", "60"]);
    assert_eq!(res, Ok(EXIT_OK), "{out}");
    assert!(out.contains("[heater-calibrate] "), "{out}");
    assert!(out.contains("control \"model\""), "{out}");
    let (res, out) = r.run(&mut c, &["heater", "calibrate", "bed", "60", "--pid"]);
    assert_eq!(res, Ok(EXIT_OK), "{out}");
    assert!(out.contains("Ziegler-Nichols"), "{out}");
    // The recommended gains come last, alone on their line.
    let last = out.trim_end().lines().last().unwrap();
    assert!(last.starts_with("control \"pid\" {"), "{out}");
    assert!(out.contains("saved to "), "{out}");
    for (args, gains) in [
        (
            &["heater", "apply", "bed", "--aggressive"][..],
            "aggressive",
        ),
        (&["heater", "apply", "bed"][..], "standard"),
    ] {
        let (res, out) = r.run(&mut c, args);
        assert_eq!(res, Ok(EXIT_OK), "{out}");
        assert!(
            out.contains(&format!("the {gains} gains are in force now and saved to")),
            "{out}"
        );
        assert_eq!(out.contains(last), gains == "standard", "{out}");
    }
    // No result to take gains from.
    let (res, _) = r.run(&mut c, &["heater", "apply", "hotend"]);
    assert!(res.unwrap_err().msg.contains("no PID calibration"));
}

/// `resonance check|measure|last|apply` on the simulated CoreXY with an
/// accelerometer: readable figures, progress live, the candidate table and
/// the config line, refusals in full, usage errors.
#[test]
fn resonance_commands() {
    let cfg = kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            root().join("configs/sim/corexy-accel-ebb36.kdl"),
            &LoadOptions {
                board_dirs: vec![root().join("configs/sim")],
                ..Default::default()
            },
        )
        .unwrap(),
    );
    let r = Rig::up_with(9, cfg, [150.0, 150.0, 20.0]);
    let mut c = r.conn();
    for w in [&["enable"][..], &["home"], &["gcode", "G1 X150 Y150 F6000"]] {
        let (res, out) = r.run(&mut c, w);
        assert_eq!(res, Ok(EXIT_OK), "{w:?}: {out}");
    }
    let (res, out) = r.run(&mut c, &["resonance", "check", "x"]);
    assert_eq!(res, Ok(EXIT_OK), "{out}");
    assert!(out.contains("X: sweep 5 to 130 Hz"), "{out}");
    let (res, out) = r.run(&mut c, &["resonance", "last"]);
    assert_eq!(res, Ok(EXIT_OK), "{out}");
    assert!(
        out.contains("X: no measurement since the daemon started"),
        "{out}"
    );
    let (res, out) = r.run(&mut c, &["resonance", "measure", "X", "--from", "2"]);
    let e = res.unwrap_err();
    assert_eq!(e.code, EXIT_FAILED, "{out}");
    assert!(
        e.msg
            .contains("frequency range 2 to 130 Hz: a sweep can go from 5 to 150 Hz"),
        "{e:?}"
    );
    let (res, out) = r.run(&mut c, &["resonance", "measure", "z"]);
    assert!(res.is_err(), "{out}");
    let (res, out) = r.run(
        &mut c,
        &["resonance", "measure", "x", "--from", "20", "--to", "70"],
    );
    assert_eq!(res, Ok(EXIT_OK), "{out}");
    for want in [
        "[resonance] resonance: X: 40 Hz",
        "X: resonance 4",
        "<- suggested",
        "remaining",
        "axis \"x\" { input-shaper \"zv\"",
    ] {
        assert!(out.contains(want), "{want}: {out}");
    }
    let (res, out) = r.run(&mut c, &["resonance", "last", "x"]);
    assert_eq!(res, Ok(EXIT_OK), "{out}");
    assert!(
        out.contains("X: resonance 4") && !out.contains("Y:"),
        "{out}"
    );
    let (res, out) = r.run(&mut c, &["resonance", "apply", "x", "mzv"]);
    assert_eq!(res, Ok(EXIT_OK), "{out}");
    assert!(
        out.contains("input-shaper \"mzv\"") && out.contains("saved to "),
        "{out}"
    );
    let (res, out) = r.run(&mut c, &["reconnect"]);
    assert_eq!(res, Ok(EXIT_OK), "{out}");
    let (res, out) = r.run(&mut c, &["resonance", "last"]);
    assert_eq!(res, Ok(EXIT_OK), "{out}");
    assert!(
        out.contains(
            "X: the measurement was cleared by a config reload or reconnect: measure again"
        ) && out.contains("Y: no measurement since the daemon started"),
        "{out}"
    );
}

/// `accel record` on the simulated CoreXY with its accelerometer made a
/// LIS2DW12, motors released: 3200 Hz refused as refused; a recording at
/// 1600 Hz prints its summary and writes the CSV (header, every sample in
/// index order with its fitted tick, every read with its residual and
/// late flag, counts as the summary says); `accel.data` refuses a stale id
/// and an unknown part; usage errors.
#[test]
fn accel_record_writes_the_csv() {
    let mut cfg = kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            root().join("configs/sim/corexy-accel-ebb36.kdl"),
            &LoadOptions {
                board_dirs: vec![root().join("configs/sim")],
                ..Default::default()
            },
        )
        .unwrap(),
    );
    cfg.accelerometers[0].kind = kiseki_proto::AccelKind::Lis2dw12;
    let r = Rig::up_with(11, cfg, [150.0, 150.0, 20.0]);
    let mut c = r.conn();
    let (res, out) = r.run(&mut c, &["accel", "record", "toolhead", "--rate", "3200"]);
    let e = res.unwrap_err();
    assert_eq!(e.code, EXIT_FAILED, "{out}");
    assert!(
        e.msg.contains("refused") && e.msg.contains("the LIS2DW12 has no 3200 Hz rate"),
        "{e:?}"
    );
    let (res, out) = r.run(&mut c, &["accel", "record", "toolhead", "--seconds", "x"]);
    assert!(res.is_err(), "{out}");
    let (res, out) = r.run(&mut c, &["accel", "list"]);
    assert!(res.is_err(), "{out}");
    // Out of range for the field: named, not "not a number".
    for (opt, v, want) in [
        (
            "--rate",
            "70000",
            "'70000' for '--rate <HZ>': give 800, 1600 or 3200",
        ),
        (
            "--range",
            "300",
            "'300' for '--range <G>': give 2, 4, 8 or 16",
        ),
    ] {
        let (res, out) = r.run(&mut c, &["accel", "record", "toolhead", opt, v]);
        let e = res.unwrap_err();
        assert!(e.msg.contains(want), "{e:?} {out}");
    }
    // A read in a stretch without a fit has no `late` either.
    let row = |res, late| {
        client::accel_read_row(&kiseki_api::AccelReadRow {
            i: 5,
            t: 99,
            r: res,
            late,
        })
    };
    assert_eq!(row(None, false), "read,5,99,,,,,");
    assert_eq!(row(Some(1.5), true), "read,5,99,,,,1.5,1");
    let file = r.dir.join("rest.csv");
    let f = file.to_str().unwrap();
    let (res, out) = r.run(
        &mut c,
        &[
            "accel",
            "record",
            "toolhead",
            "--range",
            "2",
            "--seconds",
            "3",
            f,
        ],
    );
    assert_eq!(res, Ok(EXIT_OK), "{out}");
    for want in [
        "accelerometer `toolhead` (LIS2DW12, chip id 0x44) on `tool`: 1600 Hz ±2 g",
        "stopped after the 3 s asked",
        "gaps 0 (lost 0, device dropped 0); overflows 0",
        "low zero bits 2",
        "fit, whole stream: ",
        "clock model `tool` (the accelerometer's): uncertainty",
        "clock model `main`",
        "alignment bound (`resonance.measure` leaves the phase out from 3 ms): ",
        " = timing fit ",
        " + clock model `tool` ",
        " + motion devices' clock models ",
        "wrote ",
    ] {
        assert!(out.contains(want), "{want}: {out}");
    }
    let csv = std::fs::read_to_string(&file).unwrap();
    let mut lines = csv.lines();
    assert_eq!(lines.next(), Some(client::ACCEL_CSV_HEADER));
    let (mut samples, mut reads) = (Vec::new(), Vec::new());
    for l in lines {
        let f: Vec<&str> = l.split(',').collect();
        assert_eq!(f.len(), 8, "{l}");
        match f[0] {
            "sample" => samples.push(f),
            "read" => reads.push(f),
            k => panic!("{k}: {l}"),
        }
    }
    // More than one ACCEL_DATA_MAX chunk of samples.
    assert!(samples.len() > 4096, "{}", samples.len());
    for (i, s) in samples.iter().enumerate() {
        assert_eq!(s[1].parse::<u64>().unwrap(), i as u64);
        assert!(s[2].parse::<f64>().is_ok(), "{s:?}");
        // Left-justified 14 bits.
        for v in &s[3..6] {
            assert_eq!(v.parse::<i16>().unwrap() & 3, 0, "{s:?}");
        }
        assert!(s[6].is_empty() && s[7].is_empty());
    }
    let z: f64 = samples
        .iter()
        .map(|s| s[5].parse::<f64>().unwrap())
        .sum::<f64>()
        / samples.len() as f64;
    assert!(
        (z * kiseki_proto::AccelKind::Lis2dw12.g_per_lsb(kiseki_proto::AccelRange::G2) - 1.0).abs()
            < 0.01
    );
    assert!(!reads.is_empty());
    for rd in &reads {
        assert!(
            rd[2].parse::<u64>().is_ok() && rd[6].parse::<f64>().is_ok(),
            "{rd:?}"
        );
        assert!(rd[7] == "0" || rd[7] == "1", "{rd:?}");
    }
    assert!(
        out.contains(&format!(
            "wrote {} samples and {} reads",
            samples.len(),
            reads.len()
        )),
        "{out}"
    );
    // A stale id and an unknown part.
    for (id, part, want) in [
        (99, "samples", "was replaced by recording"),
        (1, "rows", "give samples or reads"),
    ] {
        let e = c
            .call::<kiseki_api::AccelDataResult>(
                &Call::AccelData(kiseki_api::AccelDataParams {
                    id,
                    part: part.into(),
                    from: 0,
                    count: 10,
                }),
                |_| {},
            )
            .unwrap_err();
        assert!(format!("{e:?}").contains(want), "{want}: {e:?}");
    }
}

#[test]
fn objects_and_exclude_select_by_prefix() {
    let r = Rig::up(21);
    let text =
        std::fs::read_to_string(root().join("data/test-data/orca-exclude-object.gcode")).unwrap();
    std::fs::write(r.dir.join("orca.gcode"), text).unwrap();
    let mut c = r.conn();
    // No job: refused with the daemon's error (exit 1).
    for words in [&["objects"][..], &["exclude", "mid"]] {
        let e = r.run(&mut c, words).0.unwrap_err();
        assert_eq!(e.code, EXIT_FAILED, "{e}");
        assert!(e.msg.contains("no job"), "{e}");
    }
    // Usage errors.
    assert_eq!(
        r.run(&mut c, &["exclude"]).0.unwrap_err().code,
        client::EXIT_USAGE
    );
    assert_eq!(
        r.run(&mut c, &["objects", "x"]).0.unwrap_err().code,
        client::EXIT_USAGE
    );
    let (res, _) = r.run(&mut c, &["print", "orca.gcode", "--no-wait"]);
    assert_eq!(res, Ok(EXIT_OK));
    // The labels come before the start code (heating).
    let mut out = String::new();
    for _ in 0..600 {
        if let (Ok(_), o) = r.run(&mut c, &["objects"])
            && o.lines().count() == 3
        {
            out = o;
            break;
        }
        r.clock.sleep(Duration::from_millis(500));
    }
    assert!(
        out.contains("middle.stl_id_1_copy_0 center X116.0 Y104.0"),
        "{out}"
    );
    assert!(!out.contains("[excluded]"), "{out}");
    // Unknown and ambiguous prefixes are refused on the client, listing
    // the candidates; nothing is excluded.
    let e = r.run(&mut c, &["exclude", "zzz"]).0.unwrap_err();
    assert_eq!(e.code, EXIT_FAILED);
    assert!(
        e.msg.contains("no object `zzz` (objects: left_cube.stl_id_0_copy_0, middle.stl_id_1_copy_0, right.stl_id_2_copy_0)"),
        "{e}"
    );
    // The rest of the line is the name: words are joined by one space, one
    // pair of single quotes is stripped.
    let e = r.run(&mut c, &["exclude", "mid", "dle"]).0.unwrap_err();
    assert!(e.msg.contains("no object `mid dle`"), "{e}");
    let e = r.run(&mut c, &["exclude", "'zzz'"]).0.unwrap_err();
    assert!(e.msg.contains("no object `zzz`"), "{e}");
    // The empty prefix matches every object.
    let e = r.run(&mut c, &["exclude", ""]).0.unwrap_err();
    assert!(e.msg.contains("is ambiguous (matches: left_cube"), "{e}");
    let (_, o) = r.run(&mut c, &["objects"]);
    assert!(!o.contains("[excluded]"), "{o}");
    // A unique case-insensitive prefix selects.
    let (res, out) = r.run(&mut c, &["exclude", "MIDD"]);
    assert_eq!(
        (res, out.as_str()),
        (Ok(EXIT_OK), "excluded middle.stl_id_1_copy_0\n")
    );
    let (_, o) = r.run(&mut c, &["objects"]);
    assert!(o.contains("middle.stl_id_1_copy_0 [excluded]"), "{o}");
    assert!(!o.contains("left_cube.stl_id_0_copy_0 [excluded]"), "{o}");
    // Again: idempotent. The last-object rule comes from the daemon.
    assert_eq!(r.run(&mut c, &["exclude", "middle"]).0, Ok(EXIT_OK));
    assert_eq!(r.run(&mut c, &["exclude", "left"]).0, Ok(EXIT_OK));
    let e = r.run(&mut c, &["exclude", "right"]).0.unwrap_err();
    assert_eq!(e.code, EXIT_FAILED);
    assert!(e.msg.contains("is the last object still printing"), "{e}");
    // `status` names what was excluded.
    let (_, s) = r.run(&mut c, &["status"]);
    assert!(
        s.contains("excluded: left_cube.stl_id_0_copy_0, middle.stl_id_1_copy_0"),
        "{s}"
    );
    // The list the command resolved against carries the running job's
    // identifier (what `exclude` sends back), the one the state shows.
    let listed: kiseki_api::JobObjectsResult = c.call(&Call::JobObjects, |_| {}).unwrap();
    let state: kiseki_api::StateDoc = c.call(&Call::StateGet, |_| {}).unwrap();
    assert!(listed.job.is_some(), "{listed:?}");
    assert_eq!(listed.job, state.job.and_then(|j| j.id));
    let _ = r.run(&mut c, &["cancel"]);
}

#[test]
fn exclude_carries_the_job_it_was_resolved_against() {
    let r = kiseki_api::JobObjectsResult {
        job: Some("abc-7".into()),
        objects: Vec::new(),
        bed: kiseki_api::BedRange {
            x: [0.0, 1.0],
            y: [0.0, 1.0],
        },
    };
    assert_eq!(
        client::exclude_call(&r, "a"),
        Call::JobExcludeObject(kiseki_api::ExcludeObjectParams {
            name: "a".into(),
            job: Some("abc-7".into()),
        })
    );
}

#[test]
fn prefix_resolution() {
    let names = ["a_1", "a_10", "B_2", "bb"];
    // Exact beats prefix (`a_1` is a prefix of `a_10`).
    assert_eq!(client::resolve_object(&names, "a_1"), Ok("a_1"));
    assert_eq!(client::resolve_object(&names, "a_10"), Ok("a_10"));
    // Case-insensitive, unique.
    assert_eq!(client::resolve_object(&names, "b_"), Ok("B_2"));
    assert_eq!(client::resolve_object(&names, "BB"), Ok("bb"));
    let e = client::resolve_object(&names, "a").unwrap_err();
    assert_eq!(e, "`a` is ambiguous (matches: a_1, a_10)");
    let e = client::resolve_object(&names, "c").unwrap_err();
    assert_eq!(e, "no object `c` (objects: a_1, a_10, B_2, bb)");
    let e = client::resolve_object(&[], "c").unwrap_err();
    assert!(e.contains("labels no objects"), "{e}");
}

#[test]
fn resolution_ladder() {
    // Case-insensitive exact beats a longer prefix match.
    let names = ["Cube", "cube_2"];
    assert_eq!(client::resolve_object(&names, "cube"), Ok("Cube"));
    assert_eq!(client::resolve_object(&names, "Cube"), Ok("Cube"));
    assert_eq!(client::resolve_object(&names, "CUBE"), Ok("Cube"));
    assert_eq!(client::resolve_object(&names, "cube_"), Ok("cube_2"));
    // Case-sensitive exact beats case-insensitive.
    let names = ["Cube", "cube", "cube_2"];
    assert_eq!(client::resolve_object(&names, "cube"), Ok("cube"));
    assert_eq!(client::resolve_object(&names, "Cube"), Ok("Cube"));
    // Two names that differ only by case: ambiguous unless exact.
    let e = client::resolve_object(&names, "CUBE").unwrap_err();
    assert_eq!(e, "`CUBE` is ambiguous (matches: Cube, cube, cube_2)");
    let names = ["Cube", "cube"];
    let e = client::resolve_object(&names, "cUBE").unwrap_err();
    assert!(e.contains("ambiguous"), "{e}");
    // Names with spaces are exact matches too.
    let names = ["my part", "my other"];
    assert_eq!(client::resolve_object(&names, "my part"), Ok("my part"));
    assert_eq!(client::resolve_object(&names, "my p"), Ok("my part"));
}

/// `status` and `temps` read the object model; what they print is the
/// text of the state document the daemon builds from the same model.
#[test]
fn status_and_temps_read_objects_and_print_as_before() {
    let r = Rig::up(31);
    let mut c = r.conn();
    let (res, _) = r.run(&mut c, &["gcode", "M104", "S60"]);
    assert_eq!(res, Ok(EXIT_OK));
    r.clock.sleep(Duration::from_secs(3));
    let d: kiseki_api::StateDoc = c.call(&Call::StateGet, |_| {}).unwrap();
    let (res, status) = r.run(&mut c, &["status"]);
    assert_eq!(res, Ok(EXIT_OK));
    assert_eq!(status, text::status_text(&c.hello.printer, &d));
    let (res, temps) = r.run(&mut c, &["temps"]);
    assert_eq!(res, Ok(EXIT_OK));
    assert_eq!(temps, text::temps_text(&d));
    assert!(
        temps.contains("heater hotend: ") && temps.contains(" / 60 °C"),
        "{temps}"
    );
    // `--verbose`: the detail and diagnostics sections follow.
    let (res, v) = r.run(&mut c, &["status", "--verbose"]);
    assert_eq!(res, Ok(EXIT_OK));
    let verbose = format!(
        "{}{}{}",
        text::status_text(&c.hello.printer, &d),
        text::temps_detail_text(&d),
        text::diagnostics_text(&d)
    );
    assert_eq!(v, verbose);
    // The offset reads `gcode_offset`.
    let (_, o) = r.run(&mut c, &["offset", "z+0.05"]);
    let (res, o2) = r.run(&mut c, &["offset"]);
    assert_eq!((res, o2), (Ok(EXIT_OK), o));
    // In a faulted state the equality still holds (the document's `t_s` is
    // not part of any text renderer).
    let (res, _) = r.run(&mut c, &["estop"]);
    assert_eq!(res, Ok(EXIT_OK));
    let d2: kiseki_api::StateDoc = c.call(&Call::StateGet, |_| {}).unwrap();
    let (res, s2) = r.run(&mut c, &["status"]);
    assert_eq!(res, Ok(EXIT_OK), "{s2}");
    assert_eq!(s2, text::status_text(&c.hello.printer, &d2));
}

/// `model list|get|watch`: the object model for scripts.
#[test]
fn model_lists_gets_and_watches_objects() {
    let r = Rig::up(32);
    let mut c = r.conn();
    let (res, list) = r.run(&mut c, &["model", "list"]);
    assert_eq!(res, Ok(EXIT_OK));
    assert!(list.starts_with("generation "), "{list}");
    assert!(list.contains("\nheaters.hotend heater\n"), "{list}");
    assert!(list.contains("\ntoolhead toolhead\n"), "{list}");
    let (res, got) = r.run(
        &mut c,
        &["model", "get", "heaters.hotend:target,temp", "daemon"],
    );
    assert_eq!(res, Ok(EXIT_OK));
    let v: serde_json::Value = serde_json::from_str(&got).unwrap();
    let h = v["objects"]["heaters.hotend"].as_object().unwrap();
    assert_eq!(h.len(), 2, "{got}");
    assert!(v["objects"]["daemon"]["summary"] == "idle", "{got}");
    // Every object without a selection.
    let (_, all) = r.run(&mut c, &["model", "get"]);
    let all: serde_json::Value = serde_json::from_str(&all).unwrap();
    assert!(all["objects"]["toolhead"]["homed"].is_object(), "{all}");
    // The daemon refuses an unknown id; a malformed one is a usage error.
    let e = r
        .run(&mut c, &["model", "get", "heaters.nope"])
        .0
        .unwrap_err();
    assert_eq!(e.code, EXIT_FAILED);
    assert!(e.msg.contains("unknown object `heaters.nope`"), "{e}");
    for bad in [
        &["model", "get", "x:"][..],
        &["model", "get", ":a"],
        &["model"],
        &["model", "watch", "--count", "z"],
        &["model", "watch", "heaters.bed", "--bogus"],
        &["model", "watch", "heaters.bed", "--count"],
    ] {
        let e = r.run(&mut c, bad).0.unwrap_err();
        assert_eq!(e.code, client::EXIT_USAGE, "{bad:?}: {e}");
    }
    // Watch: the snapshot, then deltas (the hotend heats).
    let (res, _) = r.run(&mut c, &["gcode", "M104", "S80"]);
    assert_eq!(res, Ok(EXIT_OK));
    let (res, w) = r.run(
        &mut c,
        &["model", "watch", "--count", "2", "heaters.hotend:temp"],
    );
    assert_eq!(res, Ok(EXIT_OK));
    let lines: Vec<serde_json::Value> = w
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 3, "{w}");
    // The snapshot carries the field (`null` before the first reading).
    assert!(
        lines[0]["objects"]["heaters.hotend"]
            .as_object()
            .is_some_and(|h| h.contains_key("temp")),
        "{w}"
    );
    for d in &lines[1..] {
        assert!(d["changed"]["heaters.hotend"]["temp"].is_number(), "{w}");
        assert!(d["seq"].as_u64() > lines[0]["seq"].as_u64(), "{w}");
    }
    // Not from the console (it would never end).
    let mut out = Vec::new();
    let e = client::command(&mut c, &["model", "watch"], &mut out, true).unwrap_err();
    assert_eq!(e.code, client::EXIT_USAGE);
}

#[test]
fn model_selections_parse() {
    use client::parse_select;
    let s = parse_select::<&str>(&[]).unwrap();
    assert_eq!(s, [("*".to_string(), None)].into());
    let s = parse_select(&[
        "heaters.bed:temp",
        "heaters.bed:target",
        "fans.part",
        "fans.part:duty",
    ])
    .unwrap();
    assert_eq!(
        s,
        [
            (
                "heaters.bed".to_string(),
                Some(vec!["temp".to_string(), "target".to_string()])
            ),
            ("fans.part".to_string(), None),
        ]
        .into()
    );
    assert!(parse_select(&["a:b,,c"]).is_err());
}

/// `heater set|off`, `fan set`, `speed`, `flow` as one-shot words: they
/// act and are read back from the object model.
#[test]
fn action_words_set_heaters_fans_and_factors() {
    let r = Rig::up(61);
    let mut c = r.conn();
    let target = |c: &mut Conn| -> f64 {
        let v = c
            .call_value(
                &Call::ObjectsGet(kiseki_api::objects::ObjectsGetParams {
                    select: [("heaters.hotend".to_string(), None)].into(),
                }),
                &mut |_| {},
            )
            .unwrap();
        v["objects"]["heaters.hotend"]["target"].as_f64().unwrap()
    };
    let (res, o) = r.run(&mut c, &["heater", "set", "hotend", "150"]);
    assert_eq!(res, Ok(EXIT_OK), "{o}");
    assert!(o.contains("machine "), "{o}");
    assert_eq!(target(&mut c), 150.0);
    let (res, o) = r.run(&mut c, &["heater", "off", "hotend"]);
    assert_eq!(res, Ok(EXIT_OK), "{o}");
    assert_eq!(target(&mut c), 0.0);
    // Refused by the daemon: above max-target.
    let (res, _) = r.run(&mut c, &["heater", "set", "hotend", "300"]);
    assert_eq!(res.unwrap_err().code, EXIT_FAILED);
    // Refused by the client: no request.
    let (res, _) = r.run(&mut c, &["heater", "set", "hotend", "-5"]);
    assert_eq!(res.unwrap_err().code, client::EXIT_USAGE);

    let (res, o) = r.run(&mut c, &["fan", "set", "part", "50%"]);
    assert_eq!(res, Ok(EXIT_OK), "{o}");
    let (res, o) = r.run(&mut c, &["fan", "set", "part", "0.25"]);
    assert_eq!(res, Ok(EXIT_OK), "{o}");
    let (res, _) = r.run(&mut c, &["fan", "set", "part", "1.5"]);
    assert_eq!(res.unwrap_err().code, client::EXIT_USAGE);
    // An unknown fan is refused by the daemon.
    let (res, _) = r.run(&mut c, &["fan", "set", "nofan", "1"]);
    assert_eq!(res.unwrap_err().code, EXIT_FAILED);

    let (res, o) = r.run(&mut c, &["speed"]);
    assert_eq!((res, o.as_str()), (Ok(EXIT_OK), "speed 100 %\n"));
    let (res, o) = r.run(&mut c, &["speed", "120%"]);
    assert_eq!((res, o.as_str()), (Ok(EXIT_OK), "speed 120 %\n"));
    let (res, o) = r.run(&mut c, &["flow", "95"]);
    assert_eq!((res, o.as_str()), (Ok(EXIT_OK), "flow 95 %\n"));
    // Each word shows its own factor, the other untouched.
    let (_, o) = r.run(&mut c, &["speed"]);
    assert_eq!(o, "speed 120 %\n");
    let (_, o) = r.run(&mut c, &["flow"]);
    assert_eq!(o, "flow 95 %\n");
    let (res, _) = r.run(&mut c, &["speed", "0"]);
    assert_eq!(res.unwrap_err().code, client::EXIT_USAGE);
    // A fan-style ratio is refused with a hint; with `%` it is 1.2 %.
    let (res, _) = r.run(&mut c, &["speed", "1.2"]);
    assert_eq!(res.unwrap_err().code, client::EXIT_USAGE);
    let (_, o) = r.run(&mut c, &["speed", "12.5%"]);
    assert_eq!(o, "speed 12.5 %\n");
    // A negative is the usage error, not clap's.
    let (res, _) = r.run(&mut c, &["flow", "-5"]);
    assert_eq!(res.unwrap_err().code, client::EXIT_USAGE);
}

/// In an interactive console the action words go at once while a typed
/// line runs; a malformed one is said at once and does not queue.
#[test]
fn action_words_typed_while_a_line_runs_are_sent_at_once() {
    let r = Rig::up(62);
    // Read back through a second connection while the dwell still runs.
    let seen: Rc<RefCell<Option<(f64, f64)>>> = Rc::new(RefCell::new(None));
    let probe = {
        let seen = seen.clone();
        let mut c = r.conn();
        Box::new(move || {
            let v = c
                .call_value(
                    &Call::ObjectsGet(kiseki_api::objects::ObjectsGetParams {
                        select: [
                            ("heaters.hotend".to_string(), None),
                            ("fans.part".to_string(), None),
                        ]
                        .into(),
                    }),
                    &mut |_| {},
                )
                .unwrap();
            let t = v["objects"]["heaters.hotend"]["target"].as_f64().unwrap();
            let d = v["objects"]["fans.part"]["set_duty"].as_f64().unwrap();
            *seen.borrow_mut() = Some((t, d));
        }) as Box<dyn FnMut()>
    };
    let (res, out, took) = r.console_probe(
        true,
        &[
            (0, line("enable")),
            (0, line("G4 S600")),
            (5_000, line("heater set hotend 120")),
            (5_500, line("fan set part 40%")),
            (6_000, line("speed 130")),
            (6_500, line("flow")),
            (7_000, line("fan set part banana")),
            (7_200, line("heater set hotend")),
            (7_400, line("speed a b")),
            (7_600, line("heater calibrate hotend 200")),
            (8_000, line("skip-dwell")),
            (9_000, Input::Eof),
        ],
        Some((7_500, probe)),
    );
    assert_eq!(res, Ok(EXIT_OK), "{out}");
    assert!(took < 100.0, "{took} {out}");
    // The dwell was still running at the probe: the words had acted.
    let (t, d) = seen.borrow().expect("probe ran");
    assert_eq!(t, 120.0, "{out}");
    assert!((d - 0.4).abs() < 1e-9, "{d} {out}");
    assert!(out.contains("speed 130 %"), "{out}");
    assert!(out.contains("flow 100 %"), "{out}");
    assert!(out.contains("not a duty"), "{out}");
    // The malformed ones are said at once and not queued.
    assert!(out.contains("heater set NAME TARGET"), "{out}");
    assert!(out.contains("speed [PCT]"), "{out}");
    assert!(
        out.matches("machine ").count() >= 2,
        "heater and fan answered: {out}"
    );
}

/// `heater calibrate` is not an immediate word: it stays queued behind the
/// running line (it is not answered before `skip-dwell`).
#[test]
fn heater_calibrate_stays_queued_behind_a_running_line() {
    let r = Rig::up(64);
    let (_, out, _) = r.console(
        true,
        &[
            (0, line("enable")),
            (0, line("G4 S600")),
            (5_000, line("heater calibrate hotend 200")),
            (5_500, line("heater set hotend 120")),
            (8_000, line("skip-dwell")),
            (9_000, Input::Interrupt),
            (10_000, line("quit")),
        ],
    );
    // The immediate set answers (machine line) before the calibrate's
    // first output, which only comes after the dwell was skipped.
    let set = out.find("heater.set_target").expect(&out);
    let cal = out.find("alibrat").expect(&out);
    assert!(set < cal, "{out}");
}

/// Not interactive: an action word waits for its turn (no side channel).
#[test]
fn action_words_in_a_script_run_in_order() {
    let r = Rig::up(63);
    let (res, out, _) = r.console(
        false,
        &[(0, line("speed 110")), (0, line("speed")), (0, Input::Eof)],
    );
    assert_eq!(res, Ok(EXIT_OK), "{out}");
    assert_eq!(
        out.lines().filter(|l| *l == "speed 110 %").count(),
        2,
        "{out}"
    );
}

/// Review finding 6 of K-909: an upload's waits on its HTTP request are a
/// tick at a time with the console's watcher (keys, the screen, the
/// stop's notes) between them; the body arrives whole and the answer is
/// read.
#[test]
fn an_upload_ticks_the_watcher_while_it_waits() {
    use std::io::{Read as _, Write as _};
    let clock = Clock::real();
    let dir = std::env::temp_dir().join(format!("kiseki-cli-upload-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("cube.gcode");
    let body: Vec<u8> = (0..300_000u32)
        .map(|i| b"G1 X1\n"[i as usize % 6])
        .collect();
    std::fs::write(&file, &body).unwrap();
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap().to_string();
    let c = clock.clone();
    let server = clock
        .spawn("upload-server", move || {
            let (mut s, _) = l.accept().unwrap();
            // Slow to read and slow to answer: the client waits on both.
            c.sleep(Duration::from_millis(300));
            let mut got = Vec::new();
            let mut buf = [0u8; 65536];
            let mut want = None;
            for _ in 0..100_000 {
                let n = s.read(&mut buf).unwrap();
                got.extend_from_slice(&buf[..n]);
                if want.is_none()
                    && let Some(i) = got.windows(4).position(|w| w == b"\r\n\r\n")
                {
                    let head = String::from_utf8_lossy(&got[..i]).to_string();
                    let len: usize = head
                        .lines()
                        .find_map(|l| l.strip_prefix("Content-Length: "))
                        .unwrap()
                        .parse()
                        .unwrap();
                    want = Some(i + 4 + len);
                }
                if want.is_some_and(|w| got.len() >= w) || n == 0 {
                    break;
                }
            }
            c.sleep(Duration::from_millis(300));
            let json = r#"{"name":"cube.gcode","size":300000,"replaced":false}"#;
            write!(
                s,
                "HTTP/1.1 201 Created\r\nContent-Length: {}\r\n\r\n{json}",
                json.len()
            )
            .unwrap();
            let head_end = got.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
            got[head_end..].to_vec()
        })
        .unwrap();
    let mut ticks = 0;
    let mut out = Vec::new();
    let r = client::upload(
        file.to_str().unwrap(),
        None,
        &addr,
        None,
        &mut out,
        &mut || {
            ticks += 1;
            Ok(())
        },
    )
    .unwrap();
    assert_eq!((r.name.as_str(), r.size), ("cube.gcode", 300_000));
    assert_eq!(server.join().unwrap(), body);
    // About 600 ms of waiting at a tick (50 ms) each.
    assert!(ticks >= 6, "{ticks}");
    assert!(
        String::from_utf8(out)
            .unwrap()
            .contains("uploaded cube.gcode")
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A transport whose writes of `job.pause` fail (a broken socket for that
/// one write); everything else goes to the daemon.
struct PauseFails(Local);

impl client::Transport for PauseFails {
    fn send(&mut self, call: &Call) -> Res<u64> {
        if *call == Call::JobPause {
            return Err(client::Fail::no_daemon(
                "the connection to the daemon was lost: broken pipe",
            ));
        }
        self.0.send(call)
    }
    fn poll(&mut self, wait: Duration) -> Res<Option<kiseki_api::ServerMessage>> {
        self.0.poll(wait)
    }
    fn clock(&self) -> Clock {
        self.0.clock()
    }
}

/// The answers a front end got: (tag, result).
type Got = Rc<RefCell<Vec<(u64, Result<serde_json::Value, String>)>>>;

/// A front end with timed inputs that keeps the answers it gets.
struct Answers {
    inputs: Timed,
    got: Got,
}

impl console::Front for Answers {
    fn poll(&mut self) -> Option<Input> {
        self.inputs.poll()
    }
    fn line(&mut self, _kind: console::Kind, _text: &str) {}
    fn answer(&mut self, tag: u64, r: Result<serde_json::Value, console::AnswerError>) {
        self.got.borrow_mut().push((tag, r.map_err(|e| e.text)));
    }
}

/// A front end's request whose write fails is answered (with why), idle
/// and while a line runs; the session ends with the error (review finding
/// 7 of K-910: the tag was never answered).
#[test]
fn a_send_whose_write_fails_is_answered() {
    for busy in [false, true] {
        let r = Rig::up(23);
        let mut script = vec![(0, line("enable"))];
        if busy {
            script.push((100, line("G4 S30")));
        }
        script.push((
            1_000,
            Input::Send {
                call: Call::JobPause,
                tag: 7,
            },
        ));
        let got: Got = Rc::new(RefCell::new(Vec::new()));
        let front = Answers {
            inputs: Timed {
                clock: r.clock.clone(),
                t0: r.clock.now(),
                v: script
                    .into_iter()
                    .map(|(ms, i)| (Duration::from_millis(ms), i))
                    .collect(),
                probe: None,
            },
            got: got.clone(),
        };
        let c = Conn::new(Box::new(PauseFails(Local::with_hello(r.local())))).unwrap();
        let (_, res) = console::run_session(c, Box::new(front), true);
        assert!(res.is_err(), "busy {busy}: {res:?}");
        let got = got.borrow();
        assert_eq!(got.len(), 1, "busy {busy}: {got:?}");
        assert_eq!(got[0].0, 7);
        let e = got[0].1.clone().unwrap_err();
        assert!(e.contains("not sent") && e.contains("broken pipe"), "{e}");
    }
}

/// The tap's words reach the daemon as its calls, and `--tap` is for Z
/// alone.
#[test]
fn the_words_of_the_tap() {
    use crate::cli::{Cli, Cmd, EddyCmd};
    use clap::Parser as _;
    let cmd = |words: &[&str]| {
        Cli::try_parse_from(std::iter::once("ks").chain(words.iter().copied()))
            .unwrap()
            .cmd
    };
    assert_eq!(
        cmd(&["home", "z", "--tap"]),
        Cmd::Home {
            axes: vec!["z".into()],
            tap: true
        }
    );
    assert_eq!(
        cmd(&["probe-at", "10", "-2", "--method", "tap"]),
        Cmd::ProbeAt {
            x: 10.0,
            y: -2.0,
            method: Some("tap".into())
        }
    );
    for (word, what) in [
        ("sensitivity", EddyCmd::Sensitivity),
        ("apply-sensitivity", EddyCmd::ApplySensitivity),
        ("apply-offset", EddyCmd::ApplyOffset),
    ] {
        assert_eq!(cmd(&["eddy", word]), Cmd::Eddy { what });
    }
}
