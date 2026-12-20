// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Toolheads by tool number on a running simulated printer, homed and
//! moved: the one toolhead of `configs/sim/ender3-toolhead-names.kdl`
//! (`tool=2`) carries the position and the homed flags, and the empty
//! toolhead 0 beside it carries none of them, in the API and in a macro.
//! With no toolhead in the config, toolhead 0 is the active one and
//! carries them.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_api::objects::{ObjectsGetParams, ObjectsGetResult};
use kiseki_api::{Call, GcodeRunParams, OutputResult};
use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_machine::sim::SimOptions;
use kiseki_printer::oneshot::{self, Signals};
use kiseki_printer::{Daemon, DaemonOptions, LocalClient};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn gcode(c: &LocalClient, line: &str) -> Result<Vec<String>, String> {
    c.call(Call::GcodeRun(GcodeRunParams { line: line.into() }))
        .map(|v| serde_json::from_value::<OutputResult>(v).unwrap().output)
        .map_err(|e| e.message)
}

const MACROS: &str = "\
gcode-macro \"T0_STATE\" {\n    gcode #\"ECHO t0 homed={printer.toolheads.t0.homed.x}\"#\n}\n\
gcode-macro \"T0_LIVE\" {\n    gcode #\"ECHO t0 live={printer.toolheads.t0.live_position.x}\"#\n}\n\
gcode-macro \"T0_POS\" {\n    gcode #\"ECHO t0 pos={printer.toolheads.t0.position.x}\"#\n}\n";

const T2_MACRO: &str = "\
gcode-macro \"T2_STATE\" {\n    gcode #\"ECHO t2 homed={printer.toolheads.t2.homed.x} \
live={printer.toolheads.t2.live_position.x} active={printer.toolheads.t2.active} \
view={printer.toolhead.live_position.x} tool={printer.toolhead.tool}\"#\n}\n";

/// Runs `body` on a daemon of `<include>` plus `extra`, written to a
/// scratch directory, after `M17`, `G28`, `G1 X50 Y60`, `M400`.
fn with_printer(name: &str, include: &str, extra: &str, body: impl FnOnce(&LocalClient)) {
    let dir = std::env::temp_dir().join(format!("kiseki-th-ids-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("printer.kdl");
    std::fs::write(
        &f,
        format!("format-version 1\ninclude \"{include}\"\n{extra}"),
    )
    .unwrap();
    let cfg = PrinterConfig::load(
        &f,
        &LoadOptions {
            board_dirs: vec![root().join("configs/boards")],
            include_dirs: vec![root().join("configs/sim"), root().join("configs/printers")],
            ..Default::default()
        },
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let cfg = kiseki_machine::sim::with_model_calibration(cfg);
    let clock = kiseki_time::World::new(3);
    let (source, _sim) = kiseki_printer::sim_source(SimOptions {
        clock: Some(clock.clone()),
        seed: 3,
        ..SimOptions::default()
    });
    let mut opts = DaemonOptions::new(name, Ok(cfg), source, dir.join("data"));
    opts.retry = None;
    let daemon = Daemon::spawn(&clock, opts).unwrap();
    let c = daemon.handle().client();
    oneshot::wait_ready(&c, &Signals::default()).unwrap();
    for l in ["M17", "G28", "G1 X50 Y60 F6000", "M400"] {
        gcode(&c, l).unwrap_or_else(|e| panic!("{l}: {e}"));
    }
    clock.sleep(std::time::Duration::from_millis(600));
    body(&c);
    daemon.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

fn objects(c: &LocalClient, ids: &[&str]) -> ObjectsGetResult {
    serde_json::from_value(
        c.call(Call::ObjectsGet(ObjectsGetParams {
            select: ids.iter().map(|id| (id.to_string(), None)).collect(),
        }))
        .unwrap(),
    )
    .unwrap()
}

#[test]
fn the_empty_toolhead_zero_carries_no_position() {
    let extra = format!("{MACROS}{T2_MACRO}");
    with_printer("names", "ender3-toolhead-names.kdl", &extra, |c| {
        let r = objects(c, &["toolheads.t0", "toolheads.t2", "toolhead"]);
        let t0 = &r.objects["toolheads.t0"];
        assert_eq!(t0["active"], json!(false));
        assert_eq!(t0["name"], Value::Null);
        assert_eq!(
            t0["live_position"],
            json!({"x": null, "y": null, "z": null})
        );
        assert_eq!(t0["homed"], json!({"x": false, "y": false, "z": false}));
        // The configured toolhead 2 is the active one and carries them.
        let t2 = &r.objects["toolheads.t2"];
        assert_eq!(t2["active"], json!(true));
        assert_eq!(t2["homed"], json!({"x": true, "y": true, "z": true}));
        assert_eq!(t2["live_position"]["x"], json!(50.0));
        assert_eq!(r.objects["toolhead"]["live_position"]["x"], json!(50.0));
        // A macro reads the same: not homed, no position.
        assert_eq!(gcode(c, "T0_STATE").unwrap(), ["t0 homed=false"]);
        for m in ["T0_LIVE", "T0_POS"] {
            let e = gcode(c, m).unwrap_err();
            assert!(e.contains("null"), "{m}: {e}");
        }
        // The configured toolhead 2 reads in a macro what the API gives.
        assert_eq!(
            gcode(c, "T2_STATE").unwrap(),
            ["t2 homed=true live=50 active=true view=50 tool=2"]
        );
    });
}

#[test]
fn without_a_toolhead_toolhead_zero_carries_the_position() {
    let strip = "remove toolhead \"t0\"\nremove stepper \"extruder\"\n";
    with_printer(
        "none",
        "ender3-skr-mini-test-fixture.kdl",
        &format!("{strip}{MACROS}"),
        |c| {
            let r = objects(c, &["toolheads.t0", "toolhead"]);
            let t0 = &r.objects["toolheads.t0"];
            assert_eq!(t0["active"], json!(true));
            assert_eq!(t0["name"], Value::Null);
            assert_eq!(t0["homed"], json!({"x": true, "y": true, "z": true}));
            assert_eq!(t0["live_position"]["x"], json!(50.0));
            assert_eq!(r.objects["toolhead"], *t0);
            assert_eq!(gcode(c, "T0_STATE").unwrap(), ["t0 homed=true"]);
            assert_eq!(gcode(c, "T0_LIVE").unwrap(), ["t0 live=50"]);
        },
    );
}
