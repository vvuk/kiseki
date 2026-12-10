// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The daemon with the test-only kinematics (K-593): a config naming one
//! that needs fitted segments does not load (what `check` prints) and the
//! daemon stays at `config-error` with no machine and no simulated
//! printer; with no toolhead position the object model shows the
//! toolhead's live position and the machine's motor position as unknown
//! (null), never zero.
//!
//! In process: the `kiseki-printer` binary a workspace test build links
//! is built without `kiseki-config`'s `test-kinematics` feature (it
//! answers `unknown value "test-warp"`), so the binary cannot be asked.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use kiseki_api::objects::{ObjectsGetParams, ObjectsGetResult};
use kiseki_api::{Call, GcodeRunParams, ReloadOutcome, ReloadResult};
use kiseki_config::kinematics::testing::{Switch, TestOptions, install};
use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_machine::sim::SimOptions;
use kiseki_printer::oneshot::{self, Signals};
use kiseki_printer::{Daemon, DaemonOptions, LocalClient};
use serde_json::Value;
use std::path::Path;
use std::time::Duration;

const NEEDS: &str = "this kinematics needs fitted segments, which this version does not have";

#[test]
fn a_config_needing_fitted_segments_stays_at_config_error() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let t = std::fs::read_to_string(root.join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
        .unwrap();
    assert!(t.contains("kinematics \"cartesian\""));
    let dir =
        std::env::temp_dir().join(format!("kiseki-printer-kin-nl-warp-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("warp.kdl");
    std::fs::write(
        &f,
        t.replace("kinematics \"cartesian\"", "kinematics \"test-warp\""),
    )
    .unwrap();
    // What `kiseki-printer check` and the daemon's start load and print
    // (`main`'s `load_config`: `PrinterConfig::load` of the file, its
    // diagnostics one per line).
    let load = {
        let (f, boards) = (f.clone(), root.join("configs/boards"));
        move || -> Result<PrinterConfig, Vec<String>> {
            PrinterConfig::load(
                &f,
                &LoadOptions {
                    board_dirs: vec![boards.clone()],
                    ..Default::default()
                },
            )
            .map_err(|e| e.0.iter().map(ToString::to_string).collect())
        }
    };
    let Err(errors) = load() else {
        panic!("the config loads")
    };
    assert!(
        errors[0].contains(NEEDS) && errors[0].contains("warp.kdl:34:"),
        "{errors:?}"
    );
    // The daemon with it (as `main` passes a config that did not load).
    let clock = kiseki_time::World::new(4);
    let (source, sim) = kiseki_printer::sim_source(SimOptions {
        clock: Some(clock.clone()),
        ..SimOptions::default()
    });
    let mut opts = DaemonOptions::new("warp", Err(errors), source, &dir);
    opts.retry = Some(Duration::from_millis(200));
    // The daemon loads the file again itself on `config.reload` (as
    // `main` sets it up).
    opts.config_file = f.display().to_string();
    opts.reload = Some(Box::new(load));
    let daemon = Daemon::spawn(&clock, opts).unwrap();
    let c = daemon.handle().client();
    for _ in 0..2 {
        let d = c.state().unwrap();
        assert_eq!(d.summary, kiseki_api::Summary::ConfigError);
        assert!(d.machine.is_none());
        assert!(d.config.errors[0].contains(NEEDS));
        clock.sleep(Duration::from_secs(2));
    }
    // `config.reload`: the daemon's own load of the file refuses it the
    // same way; still config-error, no machine, no simulated printer.
    let r: ReloadResult = serde_json::from_value(
        c.call_within(Call::ConfigReload, Duration::from_secs(60))
            .unwrap(),
    )
    .unwrap();
    assert_eq!(r.outcome, ReloadOutcome::Invalid, "{r:?}");
    assert!(r.errors[0].contains(NEEDS), "{r:?}");
    clock.sleep(Duration::from_secs(1));
    let d = c.state().unwrap();
    assert_eq!(d.summary, kiseki_api::Summary::ConfigError);
    assert!(d.machine.is_none());
    assert!(d.config.errors[0].contains(NEEDS), "{:?}", d.config.errors);
    assert!(
        sim.lock().unwrap().is_none(),
        "a simulated printer was spawned"
    );
    drop(c);
    drop(daemon);
    let _ = std::fs::remove_dir_all(&dir);
}

fn leaf(c: &LocalClient, id: &str, path: &str) -> Value {
    let res: ObjectsGetResult = serde_json::from_value(
        c.call(Call::ObjectsGet(ObjectsGetParams {
            select: [(id.to_string(), Some(vec![path.to_string()]))].into(),
        }))
        .unwrap(),
    )
    .unwrap();
    let mut v = &res.objects[id];
    for s in path.split('.') {
        v = v.get(s).unwrap_or(&Value::Null);
    }
    v.clone()
}

#[test]
fn no_position_is_null_in_the_object_model() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut cfg = kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            root.join("configs/printers/ender3-skr-mini-test-fixture.kdl"),
            &LoadOptions {
                board_dirs: vec![root.join("configs/boards")],
                ..Default::default()
            },
        )
        .unwrap(),
    );
    let sw = Switch::new();
    install(
        &mut cfg,
        TestOptions {
            no_position: Some(sw.clone()),
            ..Default::default()
        },
    );
    let dir = std::env::temp_dir().join(format!("kiseki-printer-kin-nl-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let clock = kiseki_time::World::new(3);
    let (source, _sim) = kiseki_printer::sim_source(SimOptions {
        clock: Some(clock.clone()),
        ..SimOptions::default()
    });
    let mut opts = DaemonOptions::new("kin-nl", Ok(cfg), source, &dir);
    opts.retry = None;
    let daemon = Daemon::spawn(&clock, opts).unwrap();
    let c = daemon.handle().client();
    oneshot::wait_ready(&c, &Signals::default()).unwrap();
    for line in ["M17", "G28"] {
        c.call(Call::GcodeRun(GcodeRunParams { line: line.into() }))
            .unwrap();
    }
    for p in ["live_position.x", "live_position.y", "live_position.z"] {
        assert!(leaf(&c, "toolhead", p).is_f64(), "{p}");
    }
    sw.set(true);
    // The daemon's look at the machine is refreshed on its own beat.
    clock.sleep(std::time::Duration::from_secs(2));
    for (id, p) in [
        ("toolhead", "live_position.x"),
        ("toolhead", "live_position.y"),
        ("toolhead", "live_position.z"),
        ("machine", "motor_position.x"),
    ] {
        assert!(leaf(&c, id, p).is_null(), "{id}.{p}: {}", leaf(&c, id, p));
    }
    // Homed is not the same as known.
    assert_eq!(leaf(&c, "toolhead", "homed.x"), Value::Bool(true));
    sw.set(false);
    clock.sleep(std::time::Duration::from_secs(2));
    assert!(leaf(&c, "toolhead", "live_position.x").is_f64());
    drop(c);
    drop(daemon);
    let _ = std::fs::remove_dir_all(&dir);
}
