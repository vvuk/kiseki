// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The machine's idle timeout seen through the daemon, in virtual time:
//! the state document carries the setting and the time left, an output
//! action restarts the clock and a state read does not, the release is
//! one `info` event, and the state is `configured` afterwards.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_api::{
    Call, FanSetParams, HeaterSetTargetParams, LogGetParams, LogResult, StateDoc, Summary,
};
use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_machine::sim::SimOptions;
use kiseki_printer::{Daemon, DaemonOptions, LocalClient};
use kiseki_time::Clock;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

static DIRS: AtomicU32 = AtomicU32::new(0);

struct Rig {
    clock: Clock,
    daemon: Option<Daemon>,
    dir: PathBuf,
}

impl Rig {
    fn up(timeout: Option<Duration>) -> (Rig, LocalClient) {
        let mut cfg = kiseki_machine::sim::with_model_calibration(
            PrinterConfig::load(
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../../configs/printers/ender3-skr-mini-test-fixture.kdl"),
                &LoadOptions::default(),
            )
            .unwrap(),
        );
        cfg.machine.idle_timeout = timeout;
        let dir = std::env::temp_dir().join(format!(
            "kiseki-printer-idle-{}-{}",
            std::process::id(),
            DIRS.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let clock = kiseki_time::World::new(31);
        let (source, _sim) = kiseki_printer::sim_source(SimOptions {
            clock: Some(clock.clone()),
            seed: 31,
            start: Some([100.0, 100.0, 10.0]),
            ..SimOptions::default()
        });
        let opts = DaemonOptions::new("ender3-skr-mini-test-fixture", Ok(cfg), source, &dir);
        let daemon = Daemon::spawn(&clock, opts).unwrap();
        let r = Rig {
            clock,
            daemon: Some(daemon),
            dir,
        };
        let c = r.daemon.as_ref().unwrap().handle().client();
        let d = c
            .wait_state(Duration::from_secs(30), |d| {
                d.summary != Summary::Connecting
            })
            .unwrap();
        assert_eq!(d.summary, Summary::Idle, "{d:?}");
        (r, c)
    }

    fn sleep(&self, ms: u64) {
        self.clock.sleep(Duration::from_millis(ms));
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

fn machine(d: &StateDoc) -> &kiseki_api::MachineState {
    d.machine.as_ref().expect("a machine")
}

fn events(c: &LocalClient) -> Vec<String> {
    let r: LogResult = serde_json::from_value(
        c.call(Call::LogGet(LogGetParams {
            after: None,
            limit: Some(500),
        }))
        .unwrap(),
    )
    .unwrap();
    r.events.into_iter().map(|e| e.message).collect()
}

fn heater(c: &LocalClient, target: f64) {
    c.call(Call::HeaterSetTarget(HeaterSetTargetParams {
        heater: "hotend".into(),
        target,
    }))
    .unwrap();
}

#[test]
fn the_state_document_counts_down_and_the_release_is_logged() {
    let (r, c) = Rig::up(Some(Duration::from_secs(10)));
    c.call(Call::MachineEnable).unwrap();
    heater(&c, 60.0);
    c.call(Call::FanSet(FanSetParams {
        fan: "part".into(),
        duty: 0.5,
    }))
    .unwrap();
    r.sleep(4_000);
    let d = c.state().unwrap();
    let m = machine(&d);
    assert_eq!(m.idle_timeout_s, Some(10.0));
    let left = m.idle_release_in_s.expect("counting");
    // The published document is up to one publish interval old.
    assert!((5.4..=6.6).contains(&left), "{left}");
    // An output action restarts the clock; reads (the state above, the
    // log) do not.
    heater(&c, 60.0);
    r.sleep(8_000);
    let d = c.state().unwrap();
    assert_eq!(machine(&d).state, "ready");
    assert!(events(&c).iter().all(|e| !e.contains("idle-timeout")));
    r.sleep(2_500);
    let d = c.state().unwrap();
    let m = machine(&d);
    assert_eq!(m.state, "configured", "{m:?}");
    assert_eq!(m.idle_release_in_s, None);
    assert!(d.heaters.iter().all(|h| h.target == 0.0), "{:?}", d.heaters);
    let ev: Vec<String> = events(&c)
        .into_iter()
        .filter(|e| e.contains("idle-timeout"))
        .collect();
    assert_eq!(
        ev,
        ["machine idle for 10 s (idle-timeout): motors released, heaters and free fans off"],
        "logged once"
    );
    // Not an error state: the printer is idle and can be enabled again.
    assert_eq!(d.summary, Summary::Idle);
    c.call(Call::MachineEnable).unwrap();
}

#[test]
fn without_the_setting_the_document_says_off() {
    let (r, c) = Rig::up(None);
    c.call(Call::MachineEnable).unwrap();
    heater(&c, 60.0);
    r.sleep(30_000);
    let d = c.state().unwrap();
    let m = machine(&d);
    assert_eq!((m.idle_timeout_s, m.idle_release_in_s), (None, None));
    assert_eq!(m.state, "ready");
}
