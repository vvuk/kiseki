// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Binaries slice 3 (ksk-uwtq): the API gaps on the simulator in virtual
//! time, through an in-process client: `machine.endstops`, `probe.at`,
//! `mesh.get`, `heater.calibrate` (with abort, estop and shutdown in the
//! middle: the heater ends at zero), the state document's `sensors[]` and
//! `leds[]`, `progress` events of Z tilt, bed mesh and heater calibration,
//! and `SET_FAN_SPEED`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_api::{
    AbortEffect, AbortResult, Call, EndstopsResult, ErrorCode, GcodeRunParams,
    HeaterCalibrateParams, HeaterCalibrateResult, MeshGetResult, Notification, ProbeAtParams,
    ProbeAtResult, Summary, Topic, TopicsParams,
};
use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_machine::sim::SimOptions;
use kiseki_printer::oneshot::{self, Signals};
use kiseki_printer::{Daemon, DaemonOptions, LocalClient, SimSlot};
use kiseki_time::Clock;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The Trident printer config with its simulator-only extras layer
/// (`configs/sim/trident-manta-extras.kdl`: bound fans, standalone sensors,
/// the case light) flattened into one text, so a test can edit it and load
/// it from a temporary directory.
fn trident_sim_text() -> String {
    let printer =
        std::fs::read_to_string(root().join("configs/printers/trident-manta-ebb36.kdl")).unwrap();
    let extras =
        std::fs::read_to_string(root().join("configs/sim/trident-manta-extras.kdl")).unwrap();
    let extras: String = extras
        .lines()
        .filter(|l| !l.starts_with("format-version") && !l.starts_with("include "))
        .map(|l| format!("{l}\n"))
        .collect();
    printer + "\n" + &extras
}

static DIRS: AtomicU32 = AtomicU32::new(0);

/// A test directory, removed on drop: also when the rig's construction
/// panics before the rig exists (review finding 11: such a run left its
/// directory behind).
struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn temp_dir() -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "kiseki-printer-gaps-{}-{}",
        std::process::id(),
        DIRS.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The Ender 3 example (one heater pair, a part fan).
fn ender3() -> PrinterConfig {
    kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"),
            &LoadOptions::default(),
        )
        .unwrap(),
    )
}

/// The Trident example with its simulator-only extras (switch probe, Z
/// tilt, bed mesh, two `temperature-sensor`s, an `led`) with a `neopixel` chain added on the
/// EBB36 RGB header.
fn trident(dir: &Path) -> PrinterConfig {
    let text = trident_sim_text()
        + "\nneopixel \"strip\" output=\"tool:RGB\" {\n    count 3\n    default 0 0 0.2\n}\n";
    let f = dir.join("trident.kdl");
    std::fs::write(&f, text).unwrap();
    kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            &f,
            &LoadOptions {
                board_dirs: vec![root().join("configs/boards")],
                ..Default::default()
            },
        )
        .unwrap(),
    )
}

struct Rig {
    _clock: Clock,
    daemon: Option<Daemon>,
    sim: SimSlot,
    /// Dropped after the daemon is shut down (`Drop for Rig` runs first).
    _dir: TempDir,
}

impl Rig {
    fn new(seed: u64, trident_cfg: bool) -> Rig {
        let guard = TempDir(temp_dir());
        let dir = guard.0.clone();
        let clock = kiseki_time::World::new(seed);
        let (mut cfg, start) = if trident_cfg {
            (trident(&dir), Some([150.0, 150.0, 20.0]))
        } else {
            (ender3(), None)
        };
        // A calibration here never writes beside the example config.
        cfg.saved_data = dir.join("saved-data.kdl");
        let (source, sim) = kiseki_printer::sim_source(SimOptions {
            clock: Some(clock.clone()),
            seed,
            start,
            bed_tilt: [0.0, 0.002, -0.001],
            ..SimOptions::default()
        });
        let mut opts = DaemonOptions::new("gaps", Ok(cfg), source, &dir);
        opts.retry = None;
        let daemon = Daemon::spawn(&clock, opts).unwrap();
        Rig {
            _clock: clock,
            daemon: Some(daemon),
            sim,
            _dir: guard,
        }
    }

    fn client(&self) -> LocalClient {
        self.daemon.as_ref().unwrap().handle().client()
    }

    /// Any heater output of the simulated mainboard driven.
    fn heaters_on(&self) -> bool {
        let g = self.sim.lock().unwrap();
        g.as_ref().is_some_and(|s| {
            s.device(0)
                .thermal()
                .lock()
                .unwrap()
                .heater_on
                .iter()
                .any(|h| *h)
        })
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
    }
}

fn run(c: &LocalClient, line: &str) -> Vec<String> {
    let v = c
        .call(Call::GcodeRun(GcodeRunParams { line: line.into() }))
        .unwrap_or_else(|e| panic!("{line}: {e}"));
    serde_json::from_value::<kiseki_api::OutputResult>(v)
        .unwrap()
        .output
}

fn subscribe_events(c: &LocalClient) {
    c.call(Call::Subscribe(TopicsParams {
        topics: vec![Topic::Event],
    }))
    .unwrap();
    c.take_notifications();
}

/// The `progress` events received so far: (operation, message).
fn progress(c: &LocalClient) -> Vec<(String, String)> {
    c.take_notifications()
        .into_iter()
        .filter_map(|n| match n {
            Notification::Event(e) => e.progress.map(|p| (p, e.message)),
            _ => None,
        })
        .collect()
}

/// Wait (virtual time) for a progress event whose message contains `what`.
fn wait_progress(c: &LocalClient, what: &str) {
    for _ in 0..10_000 {
        match c.next_notification(Duration::from_secs(600)) {
            Some(Notification::Event(e)) if e.progress.is_some() && e.message.contains(what) => {
                return;
            }
            Some(_) => {}
            None => panic!("no progress event with `{what}`"),
        }
    }
    panic!("no progress event with `{what}` in 10000 notifications");
}

#[test]
fn state_document_has_sensors_and_leds_and_set_fan_works() {
    let r = Rig::new(31, true);
    let c = r.client();
    let d = oneshot::wait_ready(&c, &Signals::default()).unwrap();
    let names: Vec<&str> = d.sensors.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["chamber", "bay"], "{:?}", d.sensors);
    let leds: Vec<(&str, &str)> = d
        .leds
        .iter()
        .map(|l| (l.name.as_str(), l.kind.as_str()))
        .collect();
    assert_eq!(
        leds,
        [("case", "led"), ("strip", "neopixel")],
        "{:?}",
        d.leds
    );
    assert_eq!(d.leds[0].brightness, Some(0.0));
    assert_eq!(d.leds[1].brightness, None);
    assert_eq!(d.leds[1].colors, vec![[0.0, 0.0, 0.2, 0.0]; 3]);

    run(&c, "SET_LED LED=case BRIGHTNESS=0.5");
    run(&c, "SET_LED LED=strip RED=1 GREEN=0 BLUE=0 INDEX=2");
    run(&c, "SET_FAN_SPEED FAN=exhaust SPEED=0.5");
    // Refused: a fan another rule drives, a fan that does not exist, a
    // speed out of range.
    for bad in [
        "SET_FAN_SPEED FAN=bay-fan SPEED=0.5",
        "SET_FAN_SPEED FAN=nope SPEED=0.5",
        "SET_FAN_SPEED FAN=exhaust SPEED=2",
        "SET_FAN_SPEED SPEED=0.5",
    ] {
        let e = c
            .call(Call::GcodeRun(GcodeRunParams { line: bad.into() }))
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::Refused, "{bad}: {e:?}");
    }
    let d = c
        .wait_state(Duration::from_secs(5), |d| {
            d.leds.first().and_then(|l| l.brightness) == Some(0.5)
        })
        .unwrap();
    assert_eq!(d.leds[1].colors[1], [1.0, 0.0, 0.0, 0.0], "{:?}", d.leds);
    assert_eq!(d.leds[1].colors[0], [0.0, 0.0, 0.2, 0.0]);
    let fan = d.fans.iter().find(|f| f.name == "exhaust").unwrap();
    assert!((fan.duty - 0.5).abs() < 1e-9, "{:?}", d.fans);
    // The sensors read once the thermal service has had a report.
    let d = c
        .wait_state(Duration::from_secs(10), |d| {
            d.sensors
                .iter()
                .all(|s| s.temp.is_some() || s.fault.is_some())
        })
        .unwrap_or_else(|| panic!("{:?}", c.state().unwrap().sensors));
    assert!(
        d.sensors
            .iter()
            .any(|s| s.temp.is_some_and(|t| t > 0.0 && t < 60.0)),
        "{:?}",
        d.sensors
    );
}

#[test]
fn endstops_probe_at_mesh_and_z_tilt_progress() {
    let r = Rig::new(32, true);
    let c = r.client();
    oneshot::wait_ready(&c, &Signals::default()).unwrap();
    subscribe_events(&c);

    // Endstops: read with the motors released.
    let e: EndstopsResult = serde_json::from_value(c.call(Call::MachineEndstops).unwrap()).unwrap();
    assert!(!e.endstops.is_empty(), "{e:?}");
    assert_eq!(e.endstops[0].axis, "x");
    assert!(
        e.endstops.iter().all(|x| !x.triggered),
        "nothing pressed: {e:?}"
    );
    assert!(e.output[0].starts_with("endstop X ("), "{:?}", e.output);

    // No mesh yet; probe.at refused unhomed (the machine refuses: nothing
    // moved).
    let m: MeshGetResult = serde_json::from_value(c.call(Call::MeshGet).unwrap()).unwrap();
    assert!(m.mesh.is_none());
    let err = c
        .call(Call::ProbeAt(ProbeAtParams {
            x: 150.0,
            y: 150.0,
            ..Default::default()
        }))
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Refused, "{err:?}");
    let err = c
        .call(Call::ProbeAt(ProbeAtParams {
            x: f64::NAN,
            y: 1.0,
            ..Default::default()
        }))
        .unwrap_err();
    // NaN does not survive JSON in-process either way: refused one way or
    // the other, nothing moved.
    assert!(
        matches!(err.code, ErrorCode::BadRequest | ErrorCode::Refused),
        "{err:?}"
    );

    run(&c, "M17");
    run(&c, "G28");
    let p: ProbeAtResult = serde_json::from_value(
        c.call(Call::ProbeAt(ProbeAtParams {
            x: 150.0,
            y: 150.0,
            ..Default::default()
        }))
        .unwrap(),
    )
    .unwrap();
    assert_eq!(p.nozzle, [150.0, 150.0]);
    assert!(p.z.abs() < 1.0 && !p.samples.is_empty(), "{p:?}");
    assert!(p.output[0].starts_with("probe at X"), "{p:?}");
    // The Trident's switch probe; z is the bed surface Z from the homing
    // point (homing `position` 0 there, so the trigger Z too).
    assert_eq!(p.kind, "switch");
    // Outside the travel: refused.
    let err = c
        .call(Call::ProbeAt(ProbeAtParams {
            x: 9999.0,
            y: 150.0,
            ..Default::default()
        }))
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Refused, "{err:?}");

    // Z tilt: its passes as progress events, in order, before the answer.
    progress(&c);
    let out = run(&c, "Z_TILT_ADJUST");
    let ev = progress(&c);
    assert!(ev.len() >= 2, "{ev:?}");
    assert!(ev.iter().all(|(op, _)| op == "z-tilt"), "{ev:?}");
    // Every event's line is in the command's output, in the same order.
    let lines: Vec<&str> = ev
        .iter()
        .map(|(_, m)| m.strip_prefix("z-tilt: ").unwrap())
        .collect();
    let mut at = 0;
    for l in &lines {
        let i = out[at..]
            .iter()
            .position(|o| o.contains(l))
            .unwrap_or_else(|| panic!("`{l}` not in order in {out:?}"));
        at += i;
    }

    // Bed mesh: one progress event per point, numbered in order.
    run(&c, "G28 Z");
    run(&c, "BED_MESH_CALIBRATE");
    let ev = progress(&c);
    assert!(ev.iter().all(|(op, _)| op == "bed-mesh"), "{ev:?}");
    let m: MeshGetResult = serde_json::from_value(c.call(Call::MeshGet).unwrap()).unwrap();
    let mesh = m.mesh.expect("a mesh after BED_MESH_CALIBRATE");
    let points = (mesh.count[0] * mesh.count[1]) as usize;
    assert!(
        ev.len() >= points,
        "{} events for {points} points",
        ev.len()
    );
    assert_eq!(mesh.z.len(), mesh.count[1] as usize);
    assert!(mesh.z.iter().all(|r| r.len() == mesh.count[0] as usize));
    assert!(mesh.active);
    assert!(mesh.text.last().unwrap() == "in force", "{:?}", mesh.text);
    assert!(m.age_s >= 0.0);

    // Refused while faulted (queued class, command thread check).
    c.call(Call::Estop).unwrap();
    for call in [
        Call::MachineEndstops,
        Call::ProbeAt(ProbeAtParams {
            x: 150.0,
            y: 150.0,
            ..Default::default()
        }),
        Call::HeaterCalibrate(HeaterCalibrateParams {
            heater: "hotend".into(),
            target: 100.0,
            fan: None,
            method: kiseki_api::HeaterCalibrateMethod::Model,
        }),
    ] {
        let e = c.call(call.clone()).unwrap_err();
        assert_eq!(e.code, ErrorCode::State, "{}: {e:?}", call.method());
    }
    // mesh.get is a read: answered while faulted (the mesh is still held).
    let m: MeshGetResult = serde_json::from_value(c.call(Call::MeshGet).unwrap()).unwrap();
    assert!(m.mesh.is_some());
}

fn calibrate(heater: &str, target: f64) -> Call {
    Call::HeaterCalibrate(HeaterCalibrateParams {
        heater: heater.into(),
        target,
        fan: None,
        method: kiseki_api::HeaterCalibrateMethod::Model,
    })
}

#[test]
fn heater_calibrate_runs_with_progress_and_refuses_bad_input() {
    let r = Rig::new(33, false);
    let c = r.client();
    oneshot::wait_ready(&c, &Signals::default()).unwrap();
    subscribe_events(&c);
    for (call, code) in [
        (calibrate("nope", 100.0), ErrorCode::Refused),
        (calibrate("hotend", 9999.0), ErrorCode::Refused),
        (calibrate("hotend", -5.0), ErrorCode::Refused),
        (
            Call::HeaterCalibrate(HeaterCalibrateParams {
                heater: "hotend".into(),
                target: 100.0,
                fan: Some("nope".into()),
                method: kiseki_api::HeaterCalibrateMethod::Model,
            }),
            ErrorCode::Refused,
        ),
    ] {
        let e = c.call(call).unwrap_err();
        assert_eq!(e.code, code, "{e:?}");
    }
    let clock = c.handle().clock().clone();
    let id = c.send(calibrate("hotend", 150.0));
    let v = c
        .wait(Some(id), Duration::from_secs(3600))
        .unwrap()
        .into_result()
        .unwrap();
    let res: HeaterCalibrateResult = serde_json::from_value(v).unwrap();
    assert_eq!(res.heater, "hotend");
    assert!(
        res.model.as_ref().unwrap().gain > 0.0 && res.samples.unwrap() > 100,
        "{res:?}"
    );
    assert!(res.config_text.starts_with("control \"model\""), "{res:?}");
    let ev: Vec<String> = progress(&c)
        .into_iter()
        .map(|(op, m)| {
            assert_eq!(op, "heater-calibrate");
            m
        })
        .collect();
    let order = [
        "starting temperature",
        "heating at full power",
        "coasting",
        "holding",
        "holding",
    ];
    assert_eq!(ev.len(), order.len(), "{ev:?}");
    for (e, want) in ev.iter().zip(order) {
        assert!(e.contains(want), "`{e}` should contain `{want}`: {ev:?}");
    }

    // The PID method, from the still warm heater; it takes no fan.
    let pid = |fan: Option<&str>| {
        Call::HeaterCalibrate(HeaterCalibrateParams {
            heater: "hotend".into(),
            target: 150.0,
            fan: fan.map(Into::into),
            method: kiseki_api::HeaterCalibrateMethod::Pid,
        })
    };
    assert_eq!(
        c.call(pid(Some("part"))).unwrap_err().code,
        ErrorCode::BadRequest
    );
    let id = c.send(pid(None));
    let v = c
        .wait(Some(id), Duration::from_secs(3600))
        .unwrap()
        .into_result()
        .unwrap();
    assert!(v.get("model").is_none(), "{v}");
    let res: HeaterCalibrateResult = serde_json::from_value(v).unwrap();
    let p = res.pid.as_ref().unwrap();
    assert!(p.gains.ki < p.ziegler_nichols.ki, "{res:?}");
    assert!(res.config_text.starts_with("control \"pid\""), "{res:?}");
    let ev = progress(&c);
    assert!(ev.iter().any(|(_, m)| m.contains("cycle 4")), "{ev:?}");
    // The run ends at a switch-off, which the device's next report shows.
    clock.sleep(Duration::from_secs(1));
    let d = c.state().unwrap();
    let h = d.heaters.iter().find(|h| h.name == "hotend").unwrap();
    assert_eq!((h.target, h.duty), (0.0, 0.0), "{h:?}");
    assert_eq!(d.summary, Summary::Idle);
}

fn call_ok<T: serde::de::DeserializeOwned>(c: &LocalClient, call: Call) -> T {
    let id = c.send(call);
    let v = c
        .wait(Some(id), Duration::from_secs(3600))
        .unwrap()
        .into_result()
        .unwrap();
    serde_json::from_value(v).unwrap()
}

/// The daemon on a config of its own that a reload reads again with its
/// saved data: a calibration's result is saved, in force and in
/// `heater.last`; `heater.apply` switches the gains; a reload finds the
/// config unchanged, a reconnect starts with the saved control and clears
/// what was kept.
#[test]
fn heater_results_are_saved_kept_and_applied() {
    use kiseki_api::{
        HeaterApplyParams, HeaterApplyResult, HeaterGains, HeaterLastResult, ReloadOutcome,
        ReloadResult,
    };
    let guard = TempDir(temp_dir());
    let dir = guard.0.clone();
    let file = dir.join("p.kdl");
    std::fs::copy(
        root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"),
        &file,
    )
    .unwrap();
    let load = move || {
        PrinterConfig::load(
            &file,
            &LoadOptions {
                board_dirs: vec![root().join("configs/boards")],
                ..Default::default()
            },
        )
        .map_err(|e| vec![e.to_string()])
    };
    let clock = kiseki_time::World::new(71);
    let (source, sim) = kiseki_printer::sim_source(SimOptions {
        clock: Some(clock.clone()),
        seed: 71,
        ..SimOptions::default()
    });
    std::fs::write(dir.join("wait.gcode"), "G4 P20000\n").unwrap();
    let mut opts = DaemonOptions::new("saved", load(), source, &dir);
    opts.retry = None;
    opts.reload = Some(Box::new(load));
    let r = Rig {
        _clock: clock.clone(),
        daemon: Some(Daemon::spawn(&clock, opts).unwrap()),
        sim,
        _dir: guard,
    };
    let c = r.client();
    oneshot::wait_ready(&c, &Signals::default()).unwrap();
    let saved = dir.join("p.saved-data.kdl").display().to_string();
    let last = || call_ok::<HeaterLastResult>(&c, Call::HeaterLast).heaters;
    let apply = |gains| {
        Call::HeaterApply(HeaterApplyParams {
            heater: "hotend".into(),
            gains,
        })
    };
    let control = || {
        clock.sleep(Duration::from_secs(1));
        let d = c.state().unwrap();
        let h = d.heaters.iter().find(|h| h.name == "hotend").unwrap();
        h.control.clone().unwrap()
    };
    assert_eq!(last(), []);
    let e = c.call(apply(HeaterGains::Standard)).unwrap_err();
    assert!(e.message.contains("no PID calibration"), "{e:?}");

    // A model.
    let res: HeaterCalibrateResult = call_ok(&c, calibrate("hotend", 150.0));
    assert_eq!((res.saved.as_ref(), &res.not_saved), (Some(&saved), &None));
    assert!(res.output[0].contains(&saved), "{:?}", res.output);
    assert_eq!(control(), "model");
    let l = last();
    assert_eq!((l.len(), l[0].gains, l[0].cleared), (1, None, false));
    assert_eq!(l[0].result.as_ref(), Some(&res));
    let e = c.call(apply(HeaterGains::Standard)).unwrap_err();
    assert!(e.message.contains("gave a model"), "{e:?}");

    // PID gains, then the other set, and back.
    let pid = Call::HeaterCalibrate(HeaterCalibrateParams {
        heater: "hotend".into(),
        target: 150.0,
        fan: None,
        method: kiseki_api::HeaterCalibrateMethod::Pid,
    });
    let res: HeaterCalibrateResult = call_ok(&c, pid);
    assert_eq!(control(), "pid");
    assert_eq!(last()[0].gains, Some(HeaterGains::Standard));
    for gains in [HeaterGains::Aggressive, HeaterGains::Standard] {
        let a: HeaterApplyResult = call_ok(&c, apply(gains));
        assert_eq!((a.gains, &a.saved), (gains, &saved));
        let text = std::fs::read_to_string(&saved).unwrap();
        assert!(text.contains(&a.config_text), "{text}");
        assert_eq!(
            a.config_text == res.config_text,
            gains == HeaterGains::Standard
        );
        let l = last();
        assert_eq!(l[0].gains, Some(gains));
        assert_eq!(l[0].result.as_ref().unwrap().config_text, a.config_text);
    }
    let a: HeaterApplyResult = call_ok(&c, apply(HeaterGains::Aggressive));

    // Refused with the heater on, and during a print.
    let set = |target| {
        Call::HeaterSetTarget(kiseki_api::HeaterSetTargetParams {
            heater: "hotend".into(),
            target,
        })
    };
    c.call(set(100.0)).unwrap();
    let e = c.call(apply(HeaterGains::Standard)).unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused);
    assert!(e.message.contains("turn it off first"), "{e:?}");
    c.call(set(0.0)).unwrap();
    c.call(Call::MachineEnable).unwrap();
    c.call(Call::JobStart(kiseki_api::JobStartParams {
        file: "wait.gcode".into(),
        run: None,
    }))
    .unwrap();
    let e = c.call(apply(HeaterGains::Standard)).unwrap_err();
    assert_eq!(e.code, ErrorCode::State, "{e:?}");
    c.call(Call::JobCancel).unwrap();
    for _ in 0..600 {
        if c.state().unwrap().summary != Summary::Printing {
            break;
        }
        clock.sleep(Duration::from_millis(100));
    }

    // The files say what runs: nothing to reload.
    let r1: ReloadResult = call_ok(&c, Call::ConfigReload);
    assert_eq!(r1.outcome, ReloadOutcome::Unchanged, "{r1:?}");
    assert_eq!(last()[0].gains, Some(HeaterGains::Aggressive));

    // Editing the control the saved one overrides: a note says so, and the
    // session (homing, a heater's target) stays.
    c.call(Call::MachineHome(kiseki_api::HomeParams {
        axes: vec!["x".into(), "y".into()],
    }))
    .unwrap();
    c.call(set(50.0)).unwrap();
    let config = dir.join("p.kdl");
    let text = std::fs::read_to_string(&config).unwrap();
    let was = "control \"bang-bang\" { hysteresis 2; }";
    assert!(text.contains(was));
    let warned_at = || {
        let errors = c.state().unwrap().config.errors;
        let w = errors.iter().find(|e| e.contains("beta-only")).unwrap();
        let line = w.split("p.kdl:").nth(1).unwrap().split(':').next();
        line.unwrap().parse::<usize>().unwrap()
    };
    let was_at = warned_at();
    let text = format!("// a line more\n{text}");
    let edited = text.replacen(
        was,
        "// mine\n    control \"bang-bang\" { hysteresis 2.25; }",
        1,
    );
    std::fs::write(&config, edited).unwrap();
    let r1: ReloadResult = call_ok(&c, Call::ConfigReload);
    assert_eq!(r1.outcome, ReloadOutcome::Unchanged, "{r1:?}");
    assert!(
        r1.output.iter().any(|l| l.starts_with("note: ")
            && l.contains("`control` of heater \"hotend\"")
            && l.contains("p.saved-data.kdl:")),
        "{r1:?}"
    );
    let d = c.state().unwrap();
    assert_eq!(d.machine.unwrap().homed, [true, true, false]);
    assert!(d.heaters.iter().any(|h| h.target == 50.0));
    // The warnings the state shows name the lines as they are now.
    assert_eq!(warned_at(), was_at + 1);
    c.call(set(0.0)).unwrap();

    // A run that is aborted is the latest: no older result is applied, and
    // the file stays.
    subscribe_events(&c);
    let id = c.send(calibrate("hotend", 150.0));
    wait_progress(&c, "starting temperature");
    c.call(Call::MachineAbort).unwrap();
    assert!(
        c.wait(Some(id), Duration::from_secs(5))
            .unwrap()
            .into_result()
            .is_err()
    );
    let l = last();
    assert!(l[0].error.as_ref().unwrap().contains("aborted"), "{l:?}");
    assert!(l[0].result.is_some());
    let e = c.call(apply(HeaterGains::Standard)).unwrap_err();
    assert!(e.message.contains("gave no result"), "{e:?}");
    let text = std::fs::read_to_string(&saved).unwrap();
    assert!(text.contains(&a.config_text), "{text}");

    // A new session runs the saved gains and has forgotten the runs.
    c.call(Call::SessionReconnect).unwrap();
    assert_eq!(control(), "pid");
    let held = r.daemon.as_ref().unwrap();
    let m = held.handle().machine().unwrap();
    let running = m.config().heaters[0].control.clone();
    let on_disk = PrinterConfig::load(
        dir.join("p.kdl"),
        &LoadOptions {
            board_dirs: vec![root().join("configs/boards")],
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(running, on_disk.heaters[0].control);
    drop(m);
    let l = last();
    assert_eq!((l.len(), l[0].cleared, &l[0].result), (1, true, &None));
    let e = c.call(apply(HeaterGains::Standard)).unwrap_err();
    assert!(e.message.contains("cleared"), "{e:?}");
}

/// How a calibration is ended in the middle of its hold phase.
enum End {
    Abort,
    Estop,
    Shutdown,
}

fn ended_mid_calibration(seed: u64, end: End) {
    let mut r = Rig::new(seed, false);
    let saved = r._dir.0.join("saved-data.kdl");
    let c = r.client();
    oneshot::wait_ready(&c, &Signals::default()).unwrap();
    subscribe_events(&c);
    let id = c.send(calibrate("hotend", 150.0));
    wait_progress(&c, "coasting");
    wait_progress(&c, "holding");
    // The hold's duty is a part of each switching period: look at the pin
    // all through some of them.
    let clock = c.handle().clock().clone();
    let driven = |r: &Rig| {
        (0..300).any(|_| {
            clock.sleep(Duration::from_millis(7));
            r.heaters_on()
        })
    };
    // Heating, so the end is seen to switch it off.
    let on = (0..30).any(|_| driven(&r));
    assert!(on, "the heater was never driven in the hold phase");
    match end {
        End::Abort => {
            let a: AbortResult =
                serde_json::from_value(c.call(Call::MachineAbort).unwrap()).unwrap();
            assert_eq!(a.effect, AbortEffect::Signalled, "{a:?}");
            assert_eq!(a.running.as_deref(), Some("heater.calibrate"));
            let e = c
                .wait(Some(id), Duration::from_secs(5))
                .expect("the calibration ends within 5 s of the abort")
                .into_result()
                .unwrap_err();
            assert_eq!(e.code, ErrorCode::Refused, "{e:?}");
            assert!(e.message.contains("aborted"), "{e:?}");
            // No fault: the machine keeps its state.
            let d = c.state().unwrap();
            assert_eq!(d.summary, Summary::Idle, "{d:?}");
        }
        End::Estop => {
            c.call(Call::Estop).unwrap();
            let e = c
                .wait(Some(id), Duration::from_secs(5))
                .expect("the calibration ends within 5 s of the estop")
                .into_result()
                .unwrap_err();
            assert_eq!(e.code, ErrorCode::Fault, "{e:?}");
            assert_eq!(c.state().unwrap().summary, Summary::Faulted);
        }
        End::Shutdown => {
            let t0 = clock.now();
            drop(c);
            r.daemon.take().unwrap().shutdown();
            assert!(clock.elapsed(t0) < Duration::from_secs(10));
            clock.sleep(Duration::from_secs(1));
            assert!(!driven(&r), "heater driven after the shutdown");
            assert!(!saved.exists());
            return;
        }
    }
    clock.sleep(Duration::from_secs(1));
    assert!(!driven(&r), "heater driven after the end");
    let d = c.state().unwrap();
    for h in &d.heaters {
        assert_eq!((h.target, h.duty), (0.0, 0.0), "{h:?}");
    }
    assert!(!saved.exists(), "an ended run saves nothing");
    // It stays off.
    clock.sleep(Duration::from_secs(30));
    assert!(!driven(&r));
}

#[test]
fn an_abort_mid_calibration_leaves_the_heater_off() {
    ended_mid_calibration(34, End::Abort);
}

#[test]
fn an_estop_mid_calibration_leaves_the_heater_off() {
    ended_mid_calibration(35, End::Estop);
}

#[test]
fn a_shutdown_mid_calibration_leaves_the_heater_off() {
    ended_mid_calibration(36, End::Shutdown);
}
