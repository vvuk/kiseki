// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A job and the plugin commands beside its motion, with a plugin host played
//! by the test, in virtual time.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_gcode::job::{Job, JobOptions, JobState};
use kiseki_gcode::outputs::Beside;
use kiseki_gcode::plugin::{PluginCall, PluginHost, PluginHostRef, PluginSession, SessionNext};
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::{Machine, MachineOptions};
use kiseki_time::Clock;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// The daemon's part while a plugin starts: a call waits for it as long as it
/// may, and fails when it is not there by then.
struct Starting {
    clock: Clock,
    up_at: Instant,
    not_up: AtomicU64,
    served: AtomicU64,
}

impl PluginHost for Starting {
    fn invoke(&self, call: PluginCall) -> Result<Box<dyn PluginSession>, String> {
        let most = call.still.and_then(|s| s.wait).unwrap();
        let left = self.up_at.saturating_duration_since(self.clock.now());
        self.clock.sleep(left.min(most));
        if left > most {
            self.not_up.fetch_add(1, Ordering::Relaxed);
            return Err("plugin tune is starting".into());
        }
        self.served.fetch_add(1, Ordering::Relaxed);
        Ok(Box::new(Answered))
    }
    fn warn(&self, _: &str) {}
}

/// A command that is answered at once.
struct Answered;

impl PluginSession for Answered {
    fn next(&mut self, _: Duration) -> Option<SessionNext> {
        Some(SessionNext::Done(Ok(Vec::new())))
    }
    fn heard(&mut self) -> bool {
        false
    }
    fn acted(&self) -> bool {
        false
    }
    fn answer(&mut self, _: &Machine, _: Result<Vec<String>, String>) {}
    fn alive(&self) -> Result<(), String> {
        Ok(())
    }
    fn blocking(&mut self, _: bool) -> Result<(), String> {
        Ok(())
    }
    fn end(&mut self, _: &str) {}
    fn beside(&self) -> BTreeMap<String, Beside> {
        BTreeMap::new()
    }
    fn others(&self) -> BTreeMap<String, Instant> {
        BTreeMap::new()
    }
    fn note(&self, _: &str) {}
}

fn config() -> PrinterConfig {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("gcode-job-still");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("plugin.kdl"),
        "plugin \"tune\" version=\"1\" api=0 license=\"MIT\"\nextension exec=\"x\"\ncommand \"STILL\" during-job=#true\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("top.kdl"),
        "format-version 1\ninclude \"ender3-skr-mini-test-fixture.kdl\"\nplugin \"tune\" path=\".\"\n",
    )
    .unwrap();
    let opts = LoadOptions {
        board_dirs: vec![root.join("configs/boards")],
        include_dirs: vec![root.join("configs/printers")],
        ..Default::default()
    };
    let cfg = PrinterConfig::load(dir.join("top.kdl"), &opts).unwrap();
    kiseki_machine::sim::with_model_calibration(cfg)
}

/// While the plugin of its commands starts, a print goes on without them and
/// does not stop, and it has them again once the plugin is up.
#[test]
fn a_plugin_that_starts_does_not_stop_a_print() {
    let cfg = config();
    let clock = kiseki_time::World::new(5);
    let so = SimOptions {
        clock: Some(clock.clone()),
        start: Some([100.0, 100.0, 10.0]),
        ..SimOptions::default()
    };
    let (sim, links) = SimPrinter::spawn(&cfg, &so).unwrap();
    let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    m.home(&[]).unwrap();
    // 5 s of motion, 10 ms a move.
    let print = |line: &str, starts: Duration| {
        m.queue_move([Some(10.0), None, None], None, 100.0).unwrap();
        m.wait_idle().unwrap();
        let host = Arc::new(Starting {
            clock: clock.clone(),
            up_at: clock.now() + starts,
            not_up: AtomicU64::new(0),
            served: AtomicU64::new(0),
        });
        let one = |i: u32| format!("G1 X{:.1}\n{line}\n", 10.0 + 0.2 * f64::from(i));
        let moves: String = (1..=500).map(one).collect();
        let opts = JobOptions {
            plugins: Some(PluginHostRef(host.clone())),
            ..JobOptions::default()
        };
        let (runs, from) = (m.motion_stats().runs, clock.now());
        let r = Job::from_text("t.gcode", format!("G90\nG1 F1200\n{moves}"), opts).run(&m, |_| {});
        assert_eq!(r.status.state, JobState::Done, "{:?}", r.output);
        let took = clock.elapsed(from).as_secs_f64();
        let n = |a: &AtomicU64| a.load(Ordering::Relaxed);
        let (not_up, served) = (n(&host.not_up), n(&host.served));
        println!("{line}: {took:.2} s, {not_up} waited in vain, {served} served");
        (took, m.motion_stats().runs - runs, not_up, served)
    };
    let (plain, ..) = print("M105", Duration::ZERO);
    let (took, runs, not_up, served) = print("STILL", Duration::from_millis(2500));
    assert_eq!(runs, 1);
    assert!((took - plain).abs() < 0.15, "{took} {plain}");
    assert!(not_up > 0 && served > 50, "{not_up} {served}");
    let _ = m.shutdown();
    drop(m);
    sim.stop();
}
