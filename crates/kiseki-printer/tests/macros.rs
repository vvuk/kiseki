// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Extended G-code macros under the daemon on the simulated Ender 3, in
//! virtual time: the shipped `PA_TOWER` as the job (`job.start {run}`)
//! with its progress, a macro from the console, `machine.abort` reaching a
//! console macro between its lines, and `job.start {run}` refusals.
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
"#,
    )
    .unwrap();
    let mut cfg = PrinterConfig::load(
        dir.join("top.kdl"),
        &LoadOptions {
            board_dirs: vec![root().join("configs/boards")],
            include_dirs: vec![root().join("configs/printers")],
        },
    )
    .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    let eddy = PrinterConfig::load(
        root().join("configs/printers/ender3-skr-mini-eddy.kdl"),
        &LoadOptions::default(),
    )
    .unwrap();
    cfg.macros.0.extend(eddy.macros.0.iter().cloned());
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
        let dir = std::env::temp_dir().join(format!(
            "kiseki-printer-macros-gc-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let clock = kiseki_time::World::new(seed);
        let (source, sim) = kiseki_printer::sim_source(SimOptions {
            clock: Some(clock.clone()),
            seed,
            start: Some([100.0, 100.0, 10.0]),
            ..SimOptions::default()
        });
        let mut opts = DaemonOptions::new("ender3-macros", Ok(config(tag)), source, &dir);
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
                "N5 (c) SET_FAN FAN=part SPEED=0".into(),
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
