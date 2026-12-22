// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The print times of moves, and what a plugin keeps: the daemon in virtual time with a real plugin process
//! (`test-plugin/record.rs`), the simulated ADXL345 and the mechanical
//! plant it sits on.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::host_process::{idle, plugin, ready, restart, run};
use kiseki_api::Call;
use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_machine::sim::SimOptions;
use kiseki_printer::{Daemon, DaemonOptions, HostLimits, LocalClient};
use kiseki_time::Clock;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::Duration;

const MANIFEST: &str = r#"plugin "tune" version="1.0" api=0 license="MPL-2.0"
extension exec="bin/tune"
needs "motion" "stream:accel" "excite" "driver-registers" "files"
command "REC" { param "MODE" type="string" default="sweep"; }
command "BESIDE" during-job=#true { param "MODE" type="string" default="keep"; }
object {
    field "best" type="number"
    field "note" type="string"
}
option "start" type="string" default="ok"
"#;

struct Rig {
    clock: Clock,
    daemon: Option<Daemon>,
    dir: PathBuf,
}

impl Rig {
    fn up(seed: u64, tag: &str, extra: &str) -> (Rig, LocalClient) {
        Self::with(seed, tag, extra, MANIFEST)
    }

    fn with(seed: u64, tag: &str, extra: &str, manifest: &str) -> (Rig, LocalClient) {
        let (r, c) = Self::start(kiseki_time::World::new(seed), tag, extra, manifest);
        ready(&c);
        (r, c)
    }

    fn start(clock: Clock, tag: &str, extra: &str, manifest: &str) -> (Rig, LocalClient) {
        let dir = std::env::temp_dir().join(format!("kiseki-stream-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("gcode")).unwrap();
        std::fs::create_dir_all(dir.join("tune/bin")).unwrap();
        std::os::unix::fs::symlink(plugin(), dir.join("tune/bin/tune")).unwrap();
        std::fs::write(dir.join("tune/plugin.kdl"), manifest).unwrap();
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        std::fs::write(
            dir.join("top.kdl"),
            format!(
                "format-version 1\ninclude \"corexy-accel-ebb36.kdl\"\nplugin \"tune\" path=\"tune\"\n{extra}"
            ),
        )
        .unwrap();
        let cfg = PrinterConfig::load(
            dir.join("top.kdl"),
            &LoadOptions {
                board_dirs: vec![root.join("configs/boards"), root.join("configs/sim")],
                include_dirs: vec![root.join("configs/sim")],
                ..Default::default()
            },
        )
        .unwrap();
        let cfg = kiseki_machine::sim::with_model_calibration(cfg);
        let (source, _) = kiseki_printer::sim_source(SimOptions {
            clock: Some(clock.clone()),
            start: Some([100.0, 100.0, 10.0]),
            ..SimOptions::default()
        });
        let mut opts = DaemonOptions::new("host", Ok(cfg), source, dir.join("gcode"));
        opts.run_plugins = Some(HostLimits::default());
        opts.plugin_data = Some(dir.join("plugins"));
        let daemon = Daemon::spawn(&clock, opts).unwrap();
        let r = Rig {
            clock,
            daemon: Some(daemon),
            dir,
        };
        let c = r.client();
        idle(&c);
        (r, c)
    }

    fn client(&self) -> LocalClient {
        self.daemon.as_ref().unwrap().handle().client()
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        if let Some(d) = self.daemon.take() {
            d.shutdown();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Run `REC`; its output as lines.
fn rec(c: &LocalClient, mode: &str) -> Result<Vec<String>, kiseki_api::ApiError> {
    let out = run(c, &format!("REC MODE={mode}"))?;
    Ok(out
        .iter()
        .flat_map(|l| l.lines())
        .map(String::from)
        .collect())
}

/// The numbers of an output line, its first word left out.
fn numbers(l: &str) -> Vec<f64> {
    l.split(' ').filter_map(|w| w.parse().ok()).collect()
}

#[test]
fn a_move_has_its_times() {
    let (_r, c) = Rig::up(5, "times", "");
    let out = rec(&c, "times").unwrap();
    // 50 mm at 50 mm/s and the ramps.
    let s = out[0]
        .strip_prefix("Some(")
        .unwrap()
        .split(')')
        .next()
        .unwrap();
    let s: f64 = s.parse().unwrap();
    assert!(s > 1.0 && s < 1.5 && out[0].ends_with("false"), "{out:?}");
}

/// Typed values that macros read, gone with the program; files that stay.
#[test]
fn what_a_plugin_keeps() {
    let (r, c) = Rig::up(
        14,
        "keep",
        "gcode-macro \"BEST\" {\n    gcode \"ECHO best {printer.ext.tune.best}\"\n}\n",
    );
    let best = || {
        r.clock.sleep(Duration::from_millis(600));
        let p = kiseki_api::objects::ObjectsGetParams {
            select: [("ext.tune".to_string(), Some(vec!["best".to_string()]))].into(),
        };
        c.call(Call::ObjectsGet(p)).unwrap()["objects"]["ext.tune"]["best"].clone()
    };
    assert_eq!(best(), Value::Null);
    assert!(run(&c, "BEST").is_err());
    assert_eq!(rec(&c, "set").unwrap(), ["ok"]);
    assert_eq!(best(), 41.5);
    assert_eq!(run(&c, "BEST").unwrap(), ["best 41.5"]);
    let bad = rec(&c, "set-bad").unwrap();
    assert!(bad[0].contains("`best` is a number"), "{bad:?}");
    assert!(bad[1].contains("`best`: not a finite number"), "{bad:?}");
    assert!(bad[2].contains("`best`: not a finite number"), "{bad:?}");
    assert!(bad[3].contains("no field `worst`"), "{bad:?}");
    assert!(bad[4].contains("at most 16384"), "{bad:?}");
    assert_eq!(best(), 41.5, "none of a refused call");
    let often = rec(&c, "set-often").unwrap();
    assert!(
        numbers(&often[0])[0] <= 50.0 && often[1] == "ok",
        "{often:?}"
    );
    rec(&c, "set").unwrap();

    let dir = rec(&c, "dir").unwrap();
    assert!(
        dir[0].ends_with("/plugins/tune") && dir[1] == "0",
        "{dir:?}"
    );
    restart(&c).unwrap();
    r.clock.sleep(Duration::from_secs(1));
    assert_eq!(best(), Value::Null);
    assert_eq!(rec(&c, "dir").unwrap()[1], "1");
    idle(&c);
}

/// The fields of the plugin's object.
fn best(r: &Rig, c: &LocalClient) -> Value {
    r.clock.sleep(Duration::from_millis(600));
    let p = kiseki_api::objects::ObjectsGetParams {
        select: [("ext.tune".to_string(), None)].into(),
    };
    c.call(Call::ObjectsGet(p)).unwrap()["objects"]["ext.tune"]["best"].clone()
}

/// A command that runs during a print may read and set what is the plugin's
/// own. Once the print went on without it, it sets nothing any more.
#[test]
fn a_command_beside_a_print_keeps_things() {
    let (r, c) = Rig::up(21, "beside", "");
    let print = |lines: &str| {
        let moves = "G1 X60 F6000\nG1 X100\n".repeat(12);
        let text = format!("G28\nG90\n{moves}{lines}\n{moves}");
        std::fs::write(r.dir.join("gcode/a.gcode"), text).unwrap();
        let p = serde_json::from_value(serde_json::json!({"file": "a.gcode"})).unwrap();
        c.call(Call::JobStart(p)).unwrap();
        c.wait_state(Duration::from_secs(300), |d| {
            d.summary == kiseki_api::Summary::Idle
        })
        .unwrap();
        let d = serde_json::to_string(&c.state().unwrap().last_job).unwrap();
        assert!(d.contains("\"state\":\"done\""), "{d}");
        d
    };
    print("BESIDE MODE=set\nBESIDE MODE=keep\nBESIDE MODE=times-of");
    assert_eq!(best(&r, &c), 41.5);
    assert!(r.dir.join("plugins/tune/runs").exists());
    let last = print("BESIDE MODE=late");
    assert!(last.contains("went on without"), "{last}");
    r.clock.sleep(Duration::from_secs(5));
    let late = |l: &String| l.contains("late Err(Cancelled(");
    assert_eq!(best(&r, &c), 41.5);
    assert!(crate::host_process::log(&c).iter().any(late));
}
