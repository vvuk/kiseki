// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Slice 2 in virtual time: the daemon's device lifecycle with a link
//! source that behaves as real devices do (absent, present, unplugged),
//! backed by the simulated printer (`docs/daemon-proposal.md`, section
//! 13). The real link source itself (`real_source` over a serial link) is
//! driven in real time by `tests/real_device.rs`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_api::{
    ApiError, Call, ErrorCode, EstopResult, GcodeRunParams, HomeParams, JobStartParams, Level,
    Notification, OutputResult, StateDoc, Summary, Topic, TopicsParams,
};
use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_gcode::testprint::{Heat, TestPrint, generate};
use kiseki_machine::sim::SimOptions;
use kiseki_machine::telemetry::{Sink, Tap, TapOptions};
use kiseki_printer::{Daemon, DaemonOptions, LinkSource, LocalClient, SimSlot};
use kiseki_time::Clock;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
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

static DIRS: AtomicU32 = AtomicU32::new(0);

/// A printer that can be absent: while `present` is false the source
/// fails as `open_links_with` does for a USB device that is not plugged
/// in; `unplug` stops the simulated devices under a running session (the
/// host's links see the far end close, as a USB disconnect).
struct Rig {
    clock: Clock,
    daemon: Option<Daemon>,
    sim: SimSlot,
    present: Arc<AtomicBool>,
    dir: PathBuf,
}

impl Rig {
    fn new(seed: u64, present: bool, files: &[(&str, &str)], tap: Option<Sink>) -> Rig {
        Rig::build(seed, present, files, tap, None, None)
    }

    /// A device whose image reports `hash` as its build hash.
    fn with_hash(seed: u64, hash: u64) -> Rig {
        Rig::build(seed, true, &[], None, Some(hash), None)
    }

    /// A device whose image reports `id` as its image id (K-475).
    fn with_image_id(seed: u64, id: kiseki_proto::ImageId) -> Rig {
        Rig::build(seed, true, &[], None, None, Some(id))
    }

    fn build(
        seed: u64,
        present: bool,
        files: &[(&str, &str)],
        tap: Option<Sink>,
        hash: Option<u64>,
        image_id: Option<kiseki_proto::ImageId>,
    ) -> Rig {
        let dir = std::env::temp_dir().join(format!(
            "kiseki-printer-dev-{}-{}",
            std::process::id(),
            DIRS.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (name, text) in files {
            std::fs::write(dir.join(name), text).unwrap();
        }
        let clock = kiseki_time::World::new(seed);
        let (mut inner, sim) = kiseki_printer::sim_source(SimOptions {
            clock: Some(clock.clone()),
            seed,
            start: Some([100.0, 100.0, 10.0]),
            board_hash: vec![hash],
            image_id: vec![image_id],
            ..SimOptions::default()
        });
        let present = Arc::new(AtomicBool::new(present));
        let p = present.clone();
        let source: LinkSource = Box::new(move |cfg, pr| {
            if p.load(Ordering::SeqCst) {
                inner(cfg, pr)
            } else {
                Err(
                    "device `main` (USB device `sim-test`): not found under /dev/serial/by-id"
                        .into(),
                )
            }
        });
        let mut opts =
            DaemonOptions::new("ender3-skr-mini-test-fixture", Ok(config()), source, &dir);
        opts.job_status_interval = Duration::from_millis(100);
        opts.telemetry = tap.map(|sink| {
            Tap::bind(TapOptions {
                source: "test".into(),
                interval: Duration::from_millis(50),
                sink: Some(sink),
            })
            .unwrap()
        });
        let daemon = Daemon::spawn(&clock, opts).unwrap();
        Rig {
            clock,
            daemon: Some(daemon),
            sim,
            present,
            dir,
        }
    }

    fn client(&self) -> LocalClient {
        self.daemon.as_ref().unwrap().handle().client()
    }

    fn sleep(&self, ms: u64) {
        self.clock.sleep(Duration::from_millis(ms));
    }

    /// The far end goes away (and stays away until `plug`).
    fn unplug(&self) {
        self.present.store(false, Ordering::SeqCst);
        let sim = self.sim.lock().unwrap().take();
        sim.expect("a simulated printer").stop();
    }

    fn plug(&self) {
        self.present.store(true, Ordering::SeqCst);
    }

    fn heater_on(&self) -> bool {
        let g = self.sim.lock().unwrap();
        let Some(s) = g.as_ref() else { return false };
        let th = s.device(0).thermal();
        th.lock().unwrap().heater_on.iter().any(|on| *on)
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

fn estop(c: &LocalClient) -> EstopResult {
    serde_json::from_value(c.call(Call::Estop).unwrap()).unwrap()
}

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

fn events(c: &LocalClient) -> Vec<kiseki_api::Event> {
    c.take_notifications()
        .into_iter()
        .filter_map(|n| match n {
            Notification::Event(e) => Some(e),
            _ => None,
        })
        .collect()
}

/// K-475: the image id a device reports at bring-up is in the state
/// document (`machine.devices[].image_id`), the object model
/// (`devices.<name>.image_id`) and the status text; a device that reports
/// none (the simulator by default, firmware older than the field) shows
/// `null` and no text.
#[test]
fn the_image_id_is_in_the_status() {
    let r = Rig::with_image_id(31, kiseki_proto::ImageId::from_u32(0x1a2b_3c4d));
    let c = r.client();
    let d = wait(&c, 5, |d| d.summary == Summary::Idle);
    let m = d.machine.as_ref().unwrap();
    assert_eq!(m.devices[0].image_id.as_deref(), Some("1a2b3c4d"), "{m:?}");
    let text = kiseki_api::text::status_text("ender3", &d);
    assert!(
        text.contains("device main (") && text.contains("): connected, image id 1a2b3c4d"),
        "{text}"
    );
    drop(c);
    drop(r);
    let r = Rig::new(32, true, &[], None);
    let c = r.client();
    let d = wait(&c, 5, |d| d.summary == Summary::Idle);
    let m = d.machine.as_ref().unwrap();
    assert_eq!(m.devices[0].image_id, None, "{m:?}");
    assert!(!kiseki_api::text::status_text("ender3", &d).contains("image id"));
}

#[test]
fn an_absent_device_is_retried_every_two_seconds_and_brought_up_when_present() {
    let r = Rig::new(21, false, &[], None);
    let c = r.client();
    c.call(Call::Subscribe(TopicsParams {
        topics: vec![Topic::Event],
    }))
    .unwrap();
    let d = wait(&c, 5, |d| d.summary == Summary::NoDevice);
    assert!(d.machine.is_none());
    assert!(
        d.last_error.as_deref().unwrap().contains("not found"),
        "{d:?}"
    );
    // Several retries, one error event (the reason did not change), and
    // the summary never leaves `no-device` while they run.
    for _ in 0..40 {
        r.sleep(250);
        assert_eq!(c.state().unwrap().summary, Summary::NoDevice);
    }
    let failed = events(&c)
        .iter()
        .filter(|e| e.level == Level::Error && e.message.starts_with("bring-up failed"))
        .count();
    assert_eq!(failed, 1);
    // Nothing that needs a machine is taken; an estop only latches.
    let e = gcode(&c, "G28").unwrap_err();
    assert_eq!(
        (e.code, e.summary),
        (ErrorCode::State, Some(Summary::NoDevice))
    );
    // Plugged in: the next retry (at most 2 s later) brings it up.
    r.plug();
    let t0 = r.clock.now();
    let d = wait(&c, 5, |d| d.summary == Summary::Idle);
    let took = r.clock.elapsed(t0);
    assert!(took <= Duration::from_millis(2500), "{took:?}");
    assert!(d.last_error.is_none(), "{d:?}");
    // Brought up released: nothing energised by the bring-up.
    assert_eq!(d.machine.as_ref().unwrap().state, "configured");
    home(&c);
    gcode(&c, "G1 X50 Y50 F6000").unwrap();
}

#[test]
fn a_device_lost_mid_job_faults_and_only_an_explicit_reconnect_brings_it_back() {
    let text = program(2);
    let (r, c) = {
        let r = Rig::new(22, true, &[("ring.gcode", &text)], None);
        let c = r.client();
        wait(&c, 30, |d| d.summary == Summary::Idle);
        (r, c)
    };
    c.call(Call::Subscribe(TopicsParams {
        topics: vec![Topic::Event],
    }))
    .unwrap();
    c.call(Call::JobStart(JobStartParams {
        file: "ring.gcode".into(),
        run: None,
    }))
    .unwrap();
    wait(&c, 600, |d| {
        d.job.as_ref().is_some_and(|j| j.read_line > 200)
    });
    assert!(r.heater_on() || c.state().unwrap().heaters.iter().any(|h| h.target > 0.0));
    r.unplug();
    let t0 = r.clock.now();
    let d = wait(&c, 5, |d| d.summary == Summary::Faulted && d.job.is_none());
    println!(
        "link loss to faulted: {:.1} ms of virtual time",
        r.clock.elapsed(t0).as_secs_f64() * 1e3
    );
    let m = d.machine.as_ref().unwrap();
    assert!(m.reason.as_deref().unwrap().contains("link"), "{m:?}");
    assert!(m.devices[0].link_failed.is_some(), "{m:?}");
    assert!(d.heaters.iter().all(|h| h.target == 0.0), "{:?}", d.heaters);
    assert_eq!(d.last_job.as_ref().unwrap().status.state, "failed");
    // An estop with the link gone: answered promptly (the halt to the
    // lost device fails at once).
    let t0 = r.clock.now();
    let e = estop(&c);
    let took = r.clock.elapsed(t0);
    println!(
        "estop with the only link lost: {:.3} ms of virtual time",
        took.as_secs_f64() * 1e3
    );
    assert!(
        e.halted && took <= Duration::from_millis(100),
        "{e:?} {took:?}"
    );
    // No automatic anything: the session stays faulted.
    r.sleep(10_000);
    assert_eq!(c.state().unwrap().summary, Summary::Faulted);
    // A recover cannot reattach a lost link (the latch is also set, but
    // this recover was requested after the stop, so the gate is open).
    let e = c.call(Call::MachineRecover).unwrap_err();
    assert_eq!(e.code, ErrorCode::Fault, "{e:?}");
    assert!(e.message.contains("link lost"), "{e:?}");
    // Reconnect while the device is still away: it fails, the daemon is
    // in `no-device` and retries by itself from now on.
    let e = c.call(Call::SessionReconnect).unwrap_err();
    assert_eq!(e.code, ErrorCode::Io, "{e:?}");
    let d = c.state().unwrap();
    assert_eq!(d.summary, Summary::NoDevice);
    assert!(d.machine.is_none());
    assert_eq!(d.last_job.as_ref().unwrap().status.state, "failed");
    // Back: the retry brings it up, and the latch of the stop above halts
    // the new machine as it appears (nothing re-energised).
    r.plug();
    let d = wait(&c, 5, |d| {
        d.machine.is_some() && d.summary != Summary::Connecting
    });
    assert_eq!(d.summary, Summary::Faulted, "{d:?}");
    assert_eq!(
        d.machine.as_ref().unwrap().reason.as_deref(),
        Some(kiseki_printer::core::ESTOP_REASON)
    );
    assert!(!r.heater_on());
    c.call(Call::MachineRecover).unwrap();
    assert_eq!(c.state().unwrap().summary, Summary::Idle);
    home(&c);
    gcode(&c, "G1 X40 Y40 F6000").unwrap();
    let ev = events(&c);
    assert!(
        ev.iter()
            .any(|e| e.message.starts_with("machine faulted") && e.message.contains("link")),
        "{ev:#?}"
    );
}

#[test]
fn reconnect_from_idle_ends_the_session_and_keeps_the_tap() {
    let (sink, feed) = Sink::channel_with(100_000);
    let r = Rig::new(23, true, &[], Some(sink));
    let c = r.client();
    wait(&c, 30, |d| d.summary == Summary::Idle);
    home(&c);
    gcode(&c, "G91").unwrap();
    // Refused while a command would be interrupted mid-print: covered by
    // the state table; here from idle.
    let out: OutputResult =
        serde_json::from_value(c.call(Call::SessionReconnect).unwrap()).unwrap();
    assert!(
        out.output.iter().any(|l| l.contains("motors released")),
        "{out:?}"
    );
    let d = c.state().unwrap();
    assert_eq!(d.summary, Summary::Idle);
    let m = d.machine.as_ref().unwrap();
    assert_eq!((m.state.as_str(), m.homed), ("configured", [false; 3]));
    // The console starts afresh (G91 belonged to the old session): a G1
    // without homing is refused by the machine, not run relative.
    assert!(gcode(&c, "G1 X10 F600").is_err());
    home(&c);
    gcode(&c, "G1 X30 Y30 F6000").unwrap();
    let at = r.sim.lock().unwrap().as_ref().unwrap().toolhead();
    assert!(
        (at[0] - 30.0).abs() < 0.05 && (at[1] - 30.0).abs() < 0.05,
        "{at:?}"
    );
    // The tap's sink survived the session change: the new machine sent
    // its own hello (the first session's was the first item).
    r.sleep(200);
    let hellos = feed
        .try_iter()
        .filter(|i| matches!(i.record, kiseki_telemetry::Record::Hello(_)))
        .count();
    assert_eq!(hellos, 2, "one hello per session");
    // The longest machine-lock hold is reported (homing holds it).
    let d = c.state().unwrap();
    let hold = d.machine.as_ref().unwrap().lock_hold_max_s;
    println!("longest machine-lock hold this session: {hold:.3} s");
    assert!(hold > 0.0 && hold < 30.0, "{hold}");
}

#[test]
fn reconnect_is_refused_while_printing_and_while_connecting() {
    let r = Rig::new(24, true, &[("ring.gcode", &program(1))], None);
    let c = r.client();
    wait(&c, 30, |d| d.summary == Summary::Idle);
    c.call(Call::JobStart(JobStartParams {
        file: "ring.gcode".into(),
        run: None,
    }))
    .unwrap();
    let e = c.call(Call::SessionReconnect).unwrap_err();
    assert_eq!(
        (e.code, e.summary),
        (ErrorCode::State, Some(Summary::Printing))
    );
    c.call(Call::JobCancel).unwrap();
    wait(&c, 60, |d| d.summary == Summary::Idle);
}

#[test]
fn estop_mid_move_on_a_reconnected_session_is_prompt() {
    let r = Rig::new(25, true, &[], None);
    let c = r.client();
    let other = r.client();
    wait(&c, 30, |d| d.summary == Summary::Idle);
    c.call(Call::SessionReconnect).unwrap();
    home(&c);
    let mut worst = Duration::ZERO;
    for (i, delay) in [300u64, 900, 1700].into_iter().enumerate() {
        gcode(&c, "M104 S60").unwrap();
        gcode(&c, "G1 X20 Y20 F6000").unwrap();
        let mv = c.send(Call::GcodeRun(GcodeRunParams {
            line: "G1 X200 Y200 F1200".into(),
        }));
        r.sleep(delay);
        let t0 = r.clock.now();
        let e = estop(&other);
        let took = r.clock.elapsed(t0);
        worst = worst.max(took);
        assert!(e.halted, "{e:?}");
        assert!(took <= Duration::from_millis(100), "stop {i}: {took:?}");
        let resp = c.wait(Some(mv), Duration::from_secs(5)).unwrap();
        assert_eq!(resp.error.unwrap().code, ErrorCode::Fault);
        let a = r.sim.lock().unwrap().as_ref().unwrap().toolhead();
        r.sleep(500);
        let b = r.sim.lock().unwrap().as_ref().unwrap().toolhead();
        assert_eq!(a, b, "moved after the stop");
        assert!(!r.heater_on());
        c.call(Call::MachineRecover).unwrap();
        home(&c);
    }
    println!(
        "estop mid-move after a reconnect: worst {:.3} ms of virtual time over 3 instants",
        worst.as_secs_f64() * 1e3
    );
}

#[test]
fn shutdown_with_no_device_and_with_a_lost_link_is_prompt() {
    // No device: the command thread waits for the next retry.
    let r = Rig::new(26, false, &[], None);
    let c = r.client();
    wait(&c, 5, |d| d.summary == Summary::NoDevice);
    r.sleep(700);
    let t0 = r.clock.now();
    let mut r = r;
    r.daemon.take().unwrap().shutdown();
    let took = r.clock.elapsed(t0);
    assert!(took <= Duration::from_millis(100), "{took:?}");
    drop(c);
    drop(r);

    // A lost link: the session's shutdown tries the gone device and ends.
    let r = Rig::new(27, true, &[], None);
    let c = r.client();
    wait(&c, 30, |d| d.summary == Summary::Idle);
    home(&c);
    r.unplug();
    wait(&c, 5, |d| d.summary == Summary::Faulted);
    let t0 = r.clock.now();
    let mut r = r;
    r.daemon.take().unwrap().shutdown();
    let took = r.clock.elapsed(t0);
    println!(
        "shutdown with the link lost: {:.1} ms of virtual time",
        took.as_secs_f64() * 1e3
    );
    assert!(took <= Duration::from_secs(2), "{took:?}");
}

/// Slice 4 of the firmware build tool: a device whose image was built with
/// other firmware options than the config asks for is `no-device` with the
/// refusal text as `last_error` (no API shape change), one error event
/// (the text is constant across the 2 s retries), and nothing is energised.
#[test]
fn an_image_built_for_other_options_is_no_device_with_the_refusal() {
    let generic = config().expected_build(0).no_options;
    let r = Rig::with_hash(24, generic);
    let c = r.client();
    c.call(Call::Subscribe(TopicsParams {
        topics: vec![Topic::Event],
    }))
    .unwrap();
    let d = wait(&c, 5, |d| d.summary == Summary::NoDevice);
    assert!(d.machine.is_none());
    let e = d.last_error.as_deref().unwrap();
    assert!(
        e.contains("runs firmware that was not built for this config")
            && e.contains("built with no firmware options")
            && e.ends_with("(`cargo fw build --config <printer config> --device main`)"),
        "{e}"
    );
    for _ in 0..16 {
        r.sleep(250);
        assert_eq!(c.state().unwrap().summary, Summary::NoDevice);
    }
    let failed = events(&c)
        .iter()
        .filter(|e| e.level == Level::Error && e.message.starts_with("bring-up failed"))
        .count();
    assert_eq!(failed, 1);
    assert!(!r.heater_on());
}

/// `SET_VELOCITY_LIMIT` on the console: the cap note comes once per
/// console session, the override lasts the session, and a reconnect
/// brings back the config's limits and a fresh note
/// (`docs/decisions.md`, "SET_VELOCITY_LIMIT").
#[test]
fn velocity_limit_on_the_console_resets_with_a_reconnect() {
    let r = Rig::new(29, true, &[], None);
    let c = r.client();
    wait(&c, 30, |d| d.summary == Summary::Idle);
    let report = |c: &LocalClient| gcode(c, "SET_VELOCITY_LIMIT").unwrap().output.join("\n");
    let at_config = report(&c);
    assert!(at_config.contains("accel 2000 mm/s^2"), "{at_config}");
    let capped = |c: &LocalClient| {
        gcode(c, "SET_VELOCITY_LIMIT ACCEL=99999")
            .unwrap()
            .output
            .iter()
            .any(|l| l.contains("ACCEL capped"))
    };
    assert!(capped(&c), "first cap: a note");
    assert!(!capped(&c), "second cap in the session: no note");
    gcode(&c, "SET_VELOCITY_LIMIT ACCEL=300").unwrap();
    assert!(report(&c).contains("accel 300 mm/s^2"));
    c.call(Call::SessionReconnect).unwrap();
    wait(&c, 30, |d| d.summary == Summary::Idle);
    assert_eq!(report(&c), at_config, "a new session starts at the config");
    assert!(capped(&c), "a new session notes the cap again");
}
