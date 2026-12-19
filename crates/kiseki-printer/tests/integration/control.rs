// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `config.reload` (and its SIGHUP path), `machine.abort`, `queue.clear`
//! and `log.get` on the simulated Ender 3 config, in virtual time, through
//! in-process clients.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_api::{
    AbortEffect, AbortResult, ApiError, BatchResult, Call, ErrorCode, EstopResult,
    GcodeBatchParams, GcodeOffsetParams, GcodeOffsetState, GcodeRunParams, HomeParams,
    JobStartParams, LogGetParams, LogResult, QueueClearResult, ReloadOutcome, ReloadResult,
    SkipDwellResult, StateDoc, Summary,
};
use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_gcode::testprint::{Heat, TestPrint, generate};
use kiseki_machine::sim::SimOptions;
use kiseki_printer::{Daemon, DaemonOptions, LocalClient, SimSlot};
use kiseki_time::Clock;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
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

/// The same printer with one setting changed (visible in the state as a
/// faulted machine's release countdown).
fn changed() -> PrinterConfig {
    let mut c = config();
    c.machine.faulted_release = Some(Duration::from_secs(300));
    c
}

fn broken() -> Result<PrinterConfig, Vec<String>> {
    Err(vec![
        "ender3.kdl:3:1: error: unknown node `stepers` (did you mean `steppers`?)".into(),
    ])
}

type Next = Arc<Mutex<Result<PrinterConfig, Vec<String>>>>;

static DIRS: AtomicU32 = AtomicU32::new(0);

struct Rig {
    clock: Clock,
    daemon: Option<Daemon>,
    sim: SimSlot,
    dir: PathBuf,
    /// What the next `config.reload` loads.
    next: Next,
    /// The next this many bring-ups fail (no device).
    fail: Arc<AtomicU32>,
}

impl Rig {
    fn with(seed: u64, first: Result<PrinterConfig, Vec<String>>, files: &[(&str, &str)]) -> Rig {
        Rig::with_image(seed, first, files, None)
    }

    /// `image`: the build hash the simulated device keeps reporting, whatever
    /// config is loaded (an image flashed once; `None`: it follows the config).
    fn with_image(
        seed: u64,
        first: Result<PrinterConfig, Vec<String>>,
        files: &[(&str, &str)],
        image: Option<u64>,
    ) -> Rig {
        let dir = std::env::temp_dir().join(format!(
            "kiseki-printer-control-{}-{}",
            std::process::id(),
            DIRS.fetch_add(1, Ordering::SeqCst)
        ));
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
            board_hash: vec![image],
            ..SimOptions::default()
        });
        let fail = Arc::new(AtomicU32::new(0));
        let f = fail.clone();
        let mut source = source;
        let source: kiseki_printer::LinkSource = Box::new(move |cfg, p| {
            // A source that waits tells the event log (K-638).
            (p.0)("test: waiting for the devices' previous host");
            if f.load(Ordering::SeqCst) > 0 {
                f.fetch_sub(1, Ordering::SeqCst);
                return Err("simulated: no device".into());
            }
            source(cfg, p)
        });
        let next: Next = Arc::new(Mutex::new(Ok(config())));
        let mut opts = DaemonOptions::new("ender3-skr-mini-test-fixture", first, source, &dir);
        opts.job_status_interval = Duration::from_millis(100);
        let n = next.clone();
        opts.reload = Some(Box::new(move || n.lock().unwrap().clone()));
        let daemon = Daemon::spawn(&clock, opts).unwrap();
        Rig {
            clock,
            daemon: Some(daemon),
            sim,
            dir,
            next,
            fail,
        }
    }

    fn up(seed: u64, files: &[(&str, &str)]) -> (Rig, LocalClient) {
        let r = Rig::with(seed, Ok(config()), files);
        let c = r.client();
        let d = wait(&c, 30, |d| d.summary != Summary::Connecting);
        assert_eq!(d.summary, Summary::Idle, "{d:?}");
        (r, c)
    }

    fn client(&self) -> LocalClient {
        self.daemon.as_ref().unwrap().handle().client()
    }

    fn handle(&self) -> kiseki_printer::DaemonHandle {
        self.daemon.as_ref().unwrap().handle()
    }

    fn sleep(&self, ms: u64) {
        self.clock.sleep(Duration::from_millis(ms));
    }

    fn set_next(&self, c: Result<PrinterConfig, Vec<String>>) {
        *self.next.lock().unwrap() = c;
    }

    fn toolhead(&self) -> [f64; 3] {
        self.sim.lock().unwrap().as_ref().unwrap().toolhead()
    }

    fn heaters_on(&self) -> Vec<bool> {
        let g = self.sim.lock().unwrap();
        // No simulated printer (a refused bring-up ends it): nothing is on.
        let Some(sim) = g.as_ref() else {
            return Vec::new();
        };
        let th = sim.device(0).thermal();
        th.lock().unwrap().heater_on.to_vec()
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

fn gcode(c: &LocalClient, line: &str) -> Result<serde_json::Value, ApiError> {
    c.call(Call::GcodeRun(GcodeRunParams { line: line.into() }))
}

fn send_gcode(c: &LocalClient, line: &str) -> u64 {
    c.send(Call::GcodeRun(GcodeRunParams { line: line.into() }))
}

fn home(c: &LocalClient) {
    c.call(Call::MachineEnable).unwrap();
    c.call(Call::MachineHome(HomeParams::default())).unwrap();
}

fn reload(c: &LocalClient) -> Result<ReloadResult, ApiError> {
    c.call_within(Call::ConfigReload, Duration::from_secs(60))
        .map(|v| serde_json::from_value(v).unwrap())
}

fn abort(c: &LocalClient) -> Result<AbortResult, ApiError> {
    c.call(Call::MachineAbort)
        .map(|v| serde_json::from_value(v).unwrap())
}

fn answer(c: &LocalClient, id: u64, secs: u64) -> Result<serde_json::Value, ApiError> {
    c.wait(Some(id), Duration::from_secs(secs))
        .unwrap_or_else(|| panic!("request {id} was not answered"))
        .into_result()
}

fn log(c: &LocalClient, after: Option<u64>, limit: Option<u32>) -> LogResult {
    serde_json::from_value(c.call(Call::LogGet(LogGetParams { after, limit })).unwrap()).unwrap()
}

fn all_events(c: &LocalClient) -> Vec<String> {
    log(c, None, Some(500))
        .events
        .into_iter()
        .map(|e| e.message)
        .collect()
}

fn homed(c: &LocalClient) -> [bool; 3] {
    c.state().unwrap().machine.unwrap().homed
}

/// A heated test print of `layers` layers.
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

// ---- config.reload ----

#[test]
fn reload_unchanged_invalid_and_changed() {
    let (r, c) = Rig::up(11, &[]);
    home(&c);
    gcode(&c, "M104 S50").unwrap();

    // Unchanged: nothing happens (still homed, heater target kept).
    let x = reload(&c).unwrap();
    assert_eq!(x.outcome, ReloadOutcome::Unchanged, "{x:?}");
    assert_eq!(homed(&c), [true; 3]);
    assert!(c.state().unwrap().heaters.iter().any(|h| h.target == 50.0));

    // Invalid: the diagnostics are the answer; the session is untouched.
    r.set_next(broken());
    let x = reload(&c).unwrap();
    assert_eq!(x.outcome, ReloadOutcome::Invalid, "{x:?}");
    assert_eq!(x.errors, broken().unwrap_err());
    let d = c.state().unwrap();
    assert_eq!(d.summary, Summary::Idle);
    assert!(d.config.ok, "{:?}", d.config);
    assert_eq!(homed(&c), [true; 3]);
    assert!(d.heaters.iter().any(|h| h.target == 50.0));
    assert!(
        all_events(&c)
            .iter()
            .any(|e| e.contains("does not load") && e.contains("stepers")),
    );

    // Changed: the session ends (heaters off, motors released, homing
    // lost) and comes up with the new config.
    r.set_next(Ok(changed()));
    let t0 = r.clock.now();
    let x = reload(&c).unwrap();
    let took = r.clock.elapsed(t0);
    println!(
        "config.reload (changed, idle): {:.1} ms of virtual time from request to answer",
        took.as_secs_f64() * 1e3
    );
    assert_eq!(x.outcome, ReloadOutcome::Reloaded, "{x:?}");
    assert!(
        x.output.iter().any(|l| l.contains("motors released")),
        "{x:?}"
    );
    assert!(x.machine.is_some(), "{x:?}");
    let d = wait(&c, 5, |d| d.summary == Summary::Idle && d.machine.is_some());
    assert_eq!(d.machine.as_ref().unwrap().homed, [false; 3]);
    assert!(d.heaters.iter().all(|h| h.target == 0.0), "{:?}", d.heaters);
    assert!(r.heaters_on().iter().all(|on| !on));
    // The new config is the one running: a fault releases after 300 s.
    c.call(Call::Estop).unwrap();
    let d = wait(&c, 5, |d| d.summary == Summary::Faulted);
    let rel = d.machine.unwrap().release_in_s.unwrap();
    assert!(rel <= 300.0 && rel > 290.0, "{rel}");
}

/// Review finding 6: a reload whose config implies another build hash than
/// the image on the board (the image stays: the simulated device keeps the
/// hash it was flashed with) ends the session and the new bring-up is
/// refused: `no-device` with the refusal as `last_error`, retried every 2 s,
/// nothing energised; reloading the config the image was built for brings
/// the machine back.
#[test]
fn reload_to_a_config_the_image_was_not_built_for_is_no_device() {
    let flashed = config().expected_build(0).hash;
    let r = Rig::with_image(15, Ok(config()), &[], Some(flashed));
    let c = r.client();
    let d = wait(&c, 30, |d| d.summary != Summary::Connecting);
    assert_eq!(d.summary, Summary::Idle, "{d:?}");
    home(&c);
    gcode(&c, "M104 S50").unwrap();

    // The same printer, the eddy probe on other pins: another image (its
    // clock and pull-ups would not be: they are set at run time).
    let mut other = config();
    let pins = kiseki_config::eddy_probe::EddyProbeBusConfig::Pins {
        scl: "PA9".into(),
        sda: "PA10".into(),
    };
    let p = other.eddy_probe.as_mut().unwrap();
    p.pin_refs = Some(("EXP1.8".into(), "EXP1.6".into()));
    p.bus = pins.clone();
    // the image is built for the declared bus (its `i2c-bus` option)
    let b = &mut other.i2c_buses[0];
    b.pin_refs = Some(("EXP1.8".into(), "EXP1.6".into()));
    b.bus = pins;
    assert_ne!(other.expected_build(0).hash, flashed);
    r.set_next(Ok(other));
    let x = reload(&c).unwrap();
    assert_eq!(x.outcome, ReloadOutcome::Reloaded, "{x:?}");
    let d = wait(&c, 10, |d| d.summary == Summary::NoDevice);
    assert!(d.machine.is_none());
    let e = d.last_error.as_deref().unwrap();
    assert!(
        e.starts_with("ERROR: device `main` must be reflashed: it runs firmware that was not built for this config")
            && e.contains(&format!("{flashed:#018x}"))
            && e.ends_with("(`cargo fw build --config <printer config> --device main`)"),
        "{e}"
    );
    // Retried every 2 s with the same refusal; heaters stay off.
    for _ in 0..12 {
        r.sleep(500);
        assert_eq!(c.state().unwrap().summary, Summary::NoDevice);
        assert!(r.heaters_on().iter().all(|on| !on));
    }
    let failed = all_events(&c)
        .iter()
        .filter(|e| e.contains("bring-up failed"))
        .count();
    assert_eq!(failed, 1, "one error event for a constant refusal");

    // Back to the config the image was built for.
    r.set_next(Ok(config()));
    let x = reload(&c).unwrap();
    assert_eq!(x.outcome, ReloadOutcome::Reloaded, "{x:?}");
    let d = wait(&c, 30, |d| {
        d.summary == Summary::Idle && d.machine.is_some()
    });
    assert_eq!(d.machine.as_ref().unwrap().homed, [false; 3]);
}

#[test]
fn reload_is_refused_while_printing() {
    let (r, c) = Rig::up(12, &[("ring.gcode", &program(1))]);
    home(&c);
    c.call(Call::JobStart(JobStartParams {
        file: "ring.gcode".into(),
        run: None,
    }))
    .unwrap();
    r.set_next(Ok(changed()));
    let e = reload(&c).unwrap_err();
    assert_eq!(
        (e.code, e.summary),
        (ErrorCode::State, Some(Summary::Printing)),
        "{e:?}"
    );
    // From a signal: the same refusal, as an event.
    r.handle().reload_from_signal();
    r.sleep(50);
    assert!(
        all_events(&c)
            .iter()
            .any(|e| e.contains("refused") && e.contains("config.reload")),
        "{:#?}",
        all_events(&c)
    );
    // The job goes on.
    assert_eq!(c.state().unwrap().summary, Summary::Printing);
    c.call(Call::JobCancel).unwrap();
}

#[test]
fn reload_from_a_config_error_brings_the_machine_up() {
    let r = Rig::with(13, broken(), &[]);
    let c = r.client();
    assert_eq!(c.state().unwrap().summary, Summary::ConfigError);
    // Still broken, other diagnostics: the state shows the new ones.
    r.set_next(Err(vec!["ender3.kdl:9:1: error: something else".into()]));
    let x = reload(&c).unwrap();
    assert_eq!(x.outcome, ReloadOutcome::Invalid);
    let d = c.state().unwrap();
    assert_eq!(d.summary, Summary::ConfigError);
    assert_eq!(
        d.config.errors,
        vec!["ender3.kdl:9:1: error: something else"]
    );
    // Fixed.
    r.set_next(Ok(config()));
    let x = reload(&c).unwrap();
    assert_eq!(x.outcome, ReloadOutcome::Reloaded, "{x:?}");
    let d = wait(&c, 10, |d| d.summary == Summary::Idle);
    assert!(d.config.ok);
    home(&c);
}

#[test]
fn reload_while_latched_keeps_the_latch() {
    let (r, c) = Rig::up(14, &[]);
    home(&c);
    gcode(&c, "M104 S60").unwrap();
    let e: EstopResult = serde_json::from_value(c.call(Call::Estop).unwrap()).unwrap();
    assert!(e.halted);
    r.set_next(Ok(changed()));
    let x = reload(&c).unwrap();
    assert_eq!(x.outcome, ReloadOutcome::Reloaded, "{x:?}");
    // The new machine comes up halted (new config: 300 s release).
    let d = wait(&c, 5, |d| d.summary == Summary::Faulted);
    let m = d.machine.unwrap();
    assert!(m.release_in_s.unwrap() <= 300.0, "{m:?}");
    assert!(d.heaters.iter().all(|h| h.target == 0.0));
    // Still latched: nothing else queues until a recover.
    let e = gcode(&c, "M114").unwrap_err();
    assert!(e.message.contains("latched"), "{e:?}");
    c.call(Call::MachineRecover).unwrap();
    wait(&c, 5, |d| d.summary == Summary::Idle);
    home(&c);
}

/// An `estop` at instants across a reload that changes the config: the
/// daemon always ends halted (old or new machine), never moves or heats
/// after the stop, and the stop is answered promptly (halted, or pending
/// while no machine exists).
#[test]
fn estop_racing_a_reload_always_ends_halted() {
    let mut worst = Duration::ZERO;
    for (i, at_ms) in [0u64, 2, 5, 10, 20, 40, 80].into_iter().enumerate() {
        let (r, c) = Rig::up(20 + i as u64, &[]);
        let other = r.client();
        home(&c);
        gcode(&c, "M104 S60").unwrap();
        r.set_next(Ok(changed()));
        let rl = c.send(Call::ConfigReload);
        r.sleep(at_ms);
        let t0 = r.clock.now();
        let e: EstopResult = serde_json::from_value(other.call(Call::Estop).unwrap()).unwrap();
        let took = r.clock.elapsed(t0);
        worst = worst.max(took);
        assert!(took <= Duration::from_millis(100), "{at_ms} ms: {took:?}");
        assert!(e.halted || e.pending, "{at_ms} ms: {e:?}");
        // The reload is answered (reloaded, or cancelled if the stop came
        // before it was taken).
        let ans = answer(&c, rl, 60);
        let d = wait(&c, 10, |d| {
            d.summary == Summary::Faulted && d.machine.is_some()
        });
        assert!(
            d.heaters.iter().all(|h| h.target == 0.0),
            "{at_ms} ms: {ans:?} {d:?}"
        );
        let at = r.toolhead();
        r.sleep(500);
        assert_eq!(r.toolhead(), at, "{at_ms} ms: moved after the stop");
        assert!(r.heaters_on().iter().all(|on| !on), "{at_ms} ms");
        // Latched.
        assert!(gcode(&c, "M114").unwrap_err().message.contains("latched"));
    }
    println!(
        "estop racing a config.reload: worst {:.1} ms of virtual time request to answer",
        worst.as_secs_f64() * 1e3
    );
}

#[test]
fn sighup_reload_is_logged() {
    let (r, c) = Rig::up(15, &[]);
    r.handle().reload_from_signal();
    r.sleep(100);
    let ev = all_events(&c);
    assert!(ev.iter().any(|e| e.contains("SIGHUP")), "{ev:#?}");
    assert!(
        ev.iter().any(|e| e == "config reload: unchanged"),
        "{ev:#?}"
    );
    r.set_next(Ok(changed()));
    r.handle().reload_from_signal();
    wait(&c, 10, |d| {
        d.summary == Summary::Idle && d.machine.is_some()
    });
    r.sleep(100);
    let ev = all_events(&c);
    assert!(
        ev.iter()
            .any(|e| e == "config reload: a new config applies"),
        "{ev:#?}"
    );
}

/// K-951: a reload asked for while an earlier reload brings the machine up
/// (`connecting`) is not refused: it queues behind the bring-up and runs
/// once it ends, from a signal and from the API alike.
#[test]
fn a_reload_during_a_reload_s_bring_up_runs_after_it() {
    let (r, c) = Rig::up(16, &[]);
    let h = r.handle();
    h.pause_command_at(Some("bring-up"));
    r.set_next(Ok(changed()));
    h.reload_from_signal();
    let mut polls = 0;
    while h.command_paused_at() != Some("bring-up") {
        polls += 1;
        assert!(polls < 600, "the reload's bring-up did not start");
        r.sleep(100);
    }
    wait(&c, 5, |d| d.summary == Summary::Connecting);
    // The next config, read only once the bring-up above has ended.
    r.set_next(Err(vec!["ender3.kdl:3:1: error: late".into()]));
    h.reload_from_signal();
    let api = c.send(Call::ConfigReload);
    r.sleep(200);
    let ev = all_events(&c);
    assert!(!ev.iter().any(|e| e.contains("refused")), "{ev:#?}");
    assert!(!c.answered(api), "the API reload waits for the bring-up");
    h.pause_command_at(None);
    let x: ReloadResult = serde_json::from_value(answer(&c, api, 60).unwrap()).unwrap();
    assert_eq!(x.outcome, ReloadOutcome::Invalid, "{x:?}");
    wait(&c, 10, |d| {
        d.summary == Summary::Idle && d.machine.is_some()
    });
    let ev = all_events(&c);
    assert_eq!(
        ev.iter()
            .filter(|e| *e == "config reload: a new config applies")
            .count(),
        1,
        "{ev:#?}"
    );
    // The signal's reload and the API's, both after the bring-up.
    assert_eq!(
        ev.iter()
            .filter(|e| e.contains("does not load") && e.contains("late"))
            .count(),
        2,
        "{ev:#?}"
    );
}

/// K-951 review F1: a SIGHUP burst during a reload's bring-up (a slow
/// bring-up, a `kill -HUP` loop) queues at most one waiting reload, logs
/// a handful of events, and the config last written is the one read.
#[test]
fn a_sighup_burst_during_a_bring_up_queues_one_reload() {
    let (r, c) = Rig::up(17, &[]);
    let h = r.handle();
    h.pause_command_at(Some("bring-up"));
    r.set_next(Ok(changed()));
    h.reload_from_signal();
    let mut polls = 0;
    while h.command_paused_at() != Some("bring-up") {
        polls += 1;
        assert!(polls < 600, "the reload's bring-up did not start");
        r.sleep(100);
    }
    wait(&c, 5, |d| d.summary == Summary::Connecting);
    let before = all_events(&c).len();
    for n in 0..300 {
        // Each signal follows another edit of the file.
        r.set_next(Err(vec![format!("ender3.kdl:3:1: error: edit {n}")]));
        h.reload_from_signal();
        r.sleep(20);
        assert!(c.state().unwrap().queue.pending <= 1, "after signal {n}");
    }
    let ev = all_events(&c);
    assert!(ev.len() - before <= 3, "{:#?}", &ev[before..]);
    assert!(!ev.iter().any(|e| e.contains("refused")), "{ev:#?}");
    h.pause_command_at(None);
    wait(&c, 60, |d| {
        d.summary == Summary::Idle
            && d.machine.is_some()
            && d.queue.pending == 0
            && d.queue.running.is_none()
    });
    let ev = all_events(&c);
    let read: Vec<_> = ev
        .iter()
        .filter(|e| e.contains("does not load") && e.contains("error: edit"))
        .collect();
    assert_eq!(read.len(), 1, "{ev:#?}");
    assert!(read[0].contains("error: edit 299"), "{ev:#?}");
}

// ---- machine.abort ----

fn batch(c: &LocalClient, lines: &[&str]) -> u64 {
    c.send(Call::GcodeBatch(GcodeBatchParams {
        lines: lines.iter().map(|l| l.to_string()).collect(),
        stats: false,
    }))
}

fn skip(c: &LocalClient) -> bool {
    let r: SkipDwellResult =
        serde_json::from_value(c.call(Call::MachineSkipDwell).unwrap()).unwrap();
    r.skipped
}

/// ksk-gkco (user decision 2026-12-03): an abort during an idle console
/// dwell ends it at once without a fault; the line is answered cancelled.
#[test]
fn abort_ends_an_idle_console_dwell_without_a_fault() {
    let (r, c) = Rig::up(40, &[]);
    home(&c);
    gcode(&c, "G1 X20 Y20 F6000").unwrap();
    let w = send_gcode(&c, "G4 S600");
    r.sleep(1000);
    let t0 = r.clock.now();
    let a = abort(&c).unwrap();
    assert_eq!(a.effect, AbortEffect::Signalled);
    let e = answer(&c, w, 5).unwrap_err();
    let took = r.clock.elapsed(t0);
    assert!(took < Duration::from_millis(500), "{took:?}");
    assert_eq!(e.code, ErrorCode::Cancelled, "{e:?}");
    let d = c.state().unwrap();
    assert_eq!(d.summary, Summary::Idle, "{d:?}");
    assert_eq!(homed(&c), [true; 3]);
    // The machine goes on as usual; the next dwell runs its time.
    let t1 = r.clock.now();
    gcode(&c, "G4 S2").unwrap();
    assert!(r.clock.elapsed(t1) >= Duration::from_secs(2));
    gcode(&c, "G1 X30 F6000").unwrap();
}

/// The motion queued behind an aborted idle dwell (a batch's later lines)
/// is dropped; no fault.
#[test]
fn abort_of_a_batch_dwell_drops_what_follows() {
    let (r, c) = Rig::up(41, &[]);
    home(&c);
    gcode(&c, "G1 X20 Y20 F6000").unwrap();
    let b = batch(&c, &["G4 S600", "G1 X80 F6000", "G1 Y80 F6000"]);
    r.sleep(1000);
    let t0 = r.clock.now();
    abort(&c).unwrap();
    let res: BatchResult = serde_json::from_value(answer(&c, b, 5).unwrap()).unwrap();
    assert!(r.clock.elapsed(t0) < Duration::from_millis(500));
    let f = res.failed.expect("failed");
    assert_eq!(f.error.code, ErrorCode::Cancelled, "{f:?}");
    r.sleep(1000);
    let p = r.toolhead();
    assert!(
        (p[0] - 20.0).abs() < 0.1 && (p[1] - 20.0).abs() < 0.1,
        "{p:?}"
    );
    assert_eq!(c.state().unwrap().summary, Summary::Idle);
    assert_eq!(homed(&c), [true; 3]);
}

/// ksk-gbh4 review finding 1, through the daemon: a console `G10` queued
/// behind a dwell that `machine.abort` ends is dropped with it; the
/// console forgets it, so the next `G11` neither lowers Z by the hop nor
/// pushes filament that was never pulled back.
#[test]
fn abort_of_a_dwell_forgets_a_dropped_g10() {
    let mut cfg = config();
    let x = cfg.extruder_mut().unwrap();
    x.retraction.as_mut().unwrap().z_hop = 0.4;
    let ei = x.steppers[0];
    let r = Rig::with(45, Ok(cfg), &[]);
    let c = r.client();
    wait(&c, 30, |d| d.summary == Summary::Idle);
    home(&c);
    gcode(&c, "M109 S200").unwrap();
    gcode(&c, "G1 Z5 F600").unwrap();
    gcode(&c, "G1 X20 Y20 F6000").unwrap();
    gcode(&c, "M400").unwrap();
    let steps = || r.sim.lock().unwrap().as_ref().unwrap().motor_steps()[ei];
    let (e0, z0) = (steps(), r.toolhead()[2]);
    let b = batch(&c, &["G4 S600", "G10"]);
    r.sleep(1000);
    abort(&c).unwrap();
    let res: BatchResult = serde_json::from_value(answer(&c, b, 5).unwrap()).unwrap();
    assert!(res.failed.is_some(), "{res:?}");
    assert_eq!((steps(), r.toolhead()[2]), (e0, z0), "the G10 ran");
    gcode(&c, "G11").unwrap();
    gcode(&c, "M400").unwrap();
    let z = r.toolhead()[2];
    assert!(z >= z0 - 1e-9, "G11 lowered Z from {z0} to {z}");
    assert!(steps() <= e0, "G11 pushed filament: {e0} -> {}", steps());
}

/// Review finding 6: a `machine.abort` that lands after the daemon's look
/// at its mark and before the dwell's operation start (which clears the
/// machine's abort flag) is not lost: the dwell ends at once, cancelled.
/// The hook places the abort in that window deterministically.
#[test]
fn abort_in_the_window_before_a_console_dwell_starts_is_not_lost() {
    let (r, c) = Rig::up(44, &[]);
    home(&c);
    r.daemon.as_ref().unwrap().handle().inject_abort_in_window();
    let t0 = r.clock.now();
    let e = gcode(&c, "G4 S600").unwrap_err();
    assert!(r.clock.elapsed(t0) < Duration::from_secs(1));
    assert_eq!(e.code, ErrorCode::Cancelled, "{e:?}");
    assert_eq!(c.state().unwrap().summary, Summary::Idle);
}

/// The same window for a batch line: the dwell ends at once and the rest
/// of the batch is not run.
#[test]
fn abort_in_the_window_before_a_batch_dwell_starts_is_not_lost() {
    let (r, c) = Rig::up(45, &[]);
    home(&c);
    gcode(&c, "G1 X20 Y20 F6000").unwrap();
    r.daemon.as_ref().unwrap().handle().inject_abort_in_window();
    let t0 = r.clock.now();
    let b = batch(&c, &["G4 S600", "G1 X80 F6000"]);
    let res: BatchResult = serde_json::from_value(answer(&c, b, 5).unwrap()).unwrap();
    assert!(r.clock.elapsed(t0) < Duration::from_secs(1));
    let f = res.failed.expect("failed");
    assert_eq!(f.error.code, ErrorCode::Cancelled, "{f:?}");
    r.sleep(500);
    assert!((r.toolhead()[0] - 20.0).abs() < 0.1);
}

/// K-142: a `machine.abort` that lands after the daemon's last look at its
/// mark and before a typed command's operation starts (which used to clear
/// the machine's abort flag) is not lost: the homing ends on it at once
/// instead of running to its end. After a recover the next homing runs in
/// full (the hold ended with its command).
#[test]
fn abort_before_a_typed_homing_starts_is_not_lost() {
    let (r, c) = Rig::up(47, &[]);
    c.call(Call::MachineEnable).unwrap();
    let h = r.daemon.as_ref().unwrap().handle();
    h.inject_abort_before_op();
    let t0 = r.clock.now();
    let e = c.call(Call::MachineHome(HomeParams::default()));
    assert!(e.is_err(), "the homing ran to its end: {e:?}");
    assert!(r.clock.elapsed(t0) < Duration::from_secs(1));
    assert_eq!(homed(&c), [false; 3]);
    assert_eq!(h.abort_flag_raised(), Some(false));
    c.call(Call::MachineRecover).unwrap();
    home(&c);
    assert_eq!(homed(&c), [true; 3]);
}

/// The same window for a console line whose operation is not queued
/// motion (`G28`): the abort ends it at its start.
#[test]
fn abort_before_a_console_homing_starts_is_not_lost() {
    let (r, c) = Rig::up(48, &[]);
    c.call(Call::MachineEnable).unwrap();
    let h = r.daemon.as_ref().unwrap().handle();
    h.inject_abort_before_op();
    let t0 = r.clock.now();
    let e = gcode(&c, "G28");
    assert!(e.is_err(), "the homing ran to its end: {e:?}");
    assert!(r.clock.elapsed(t0) < Duration::from_secs(1));
    assert_eq!(homed(&c), [false; 3]);
    assert_eq!(h.abort_flag_raised(), Some(false));
}

/// Delta review finding 4: an abort raised again after a line (here an
/// aborted `M109`, whose wait consumed the flag) ends with the command it
/// was meant for; the flag is down once the answer is out, so no later
/// operation can inherit it, and the next command runs in full.
#[test]
fn abort_flag_is_cleared_at_the_end_of_its_command() {
    let (r, c) = Rig::up(46, &[]);
    home(&c);
    let h = r.daemon.as_ref().unwrap().handle();
    let b = batch(&c, &["M109 S200", "G1 X30 F6000"]);
    r.sleep(1000);
    abort(&c).unwrap();
    let res: BatchResult = serde_json::from_value(answer(&c, b, 5).unwrap()).unwrap();
    assert!(res.failed.is_some(), "{res:?}");
    assert_eq!(h.abort_flag_raised(), Some(false));
    let t0 = r.clock.now();
    gcode(&c, "G4 S1").unwrap();
    assert!(r.clock.elapsed(t0) >= Duration::from_secs(1));
    assert_eq!(h.abort_flag_raised(), Some(false));
}

// ---- machine.skip_dwell ----

#[test]
fn skip_ends_a_console_dwell() {
    let (r, c) = Rig::up(42, &[]);
    home(&c);
    let w = send_gcode(&c, "G4 S600");
    r.sleep(1000);
    let t0 = r.clock.now();
    assert!(skip(&c));
    answer(&c, w, 5).unwrap();
    assert!(r.clock.elapsed(t0) < Duration::from_millis(500));
    assert_eq!(c.state().unwrap().summary, Summary::Idle);
}

#[test]
fn skip_ends_a_batch_dwell_and_the_next_line_runs() {
    let (r, c) = Rig::up(43, &[]);
    home(&c);
    gcode(&c, "G1 X20 Y20 F6000").unwrap();
    let b = batch(&c, &["G4 S600", "G1 X80 F6000"]);
    r.sleep(1000);
    let t0 = r.clock.now();
    assert!(skip(&c));
    let res: BatchResult = serde_json::from_value(answer(&c, b, 10).unwrap()).unwrap();
    assert!(res.failed.is_none(), "{res:?}");
    assert_eq!(res.lines, 2);
    assert!(r.clock.elapsed(t0) < Duration::from_secs(5));
    assert!((r.toolhead()[0] - 80.0).abs() < 0.1);
}

/// With nothing dwelling it does nothing and is not armed for the next
/// dwell; a heat wait is not ended by it.
#[test]
fn skip_with_no_dwell_does_nothing() {
    let (r, c) = Rig::up(44, &[]);
    home(&c);
    assert!(!skip(&c));
    let t0 = r.clock.now();
    gcode(&c, "G4 S3").unwrap();
    assert!(r.clock.elapsed(t0) >= Duration::from_secs(3));
    // M109: not a dwell.
    let w = send_gcode(&c, "M109 S200");
    r.sleep(500);
    assert!(!skip(&c));
    r.sleep(1000);
    assert!(!c.answered(w), "the heat wait ended");
    assert_eq!(
        c.state().unwrap().queue.running.as_deref(),
        Some("gcode.run")
    );
    abort(&c).unwrap();
    let _ = answer(&c, w, 5);
}

/// A job's dwell: skipped while printing (not an abort), the job goes on
/// to its end with every line run.
#[test]
fn skip_ends_a_job_dwell_and_the_job_continues() {
    let text = "G90\nG1 X20 Y20 F6000\nG4 S600\nG1 X40 Y30 F6000\nM114\n";
    let (r, c) = Rig::up(45, &[("dwell.gcode", text)]);
    home(&c);
    let t0 = r.clock.now();
    c.call(Call::JobStart(JobStartParams {
        file: "dwell.gcode".into(),
        run: None,
    }))
    .unwrap();
    // Wait (bounded) until the dwell is being waited out.
    let mut n = 0;
    while !skip(&c) {
        n += 1;
        assert!(n < 100, "the job's dwell never started");
        r.sleep(100);
    }
    assert_eq!(c.state().unwrap().summary, Summary::Printing);
    let d = wait(&c, 30, |d| d.job.is_none() && d.last_job.is_some());
    assert!(r.clock.elapsed(t0) < Duration::from_secs(60));
    let last = d.last_job.unwrap();
    assert_eq!(last.status.state, "done", "{:?}", last.output);
    assert_eq!(last.status.line, 5);
    let p = r.toolhead();
    assert!(
        (p[0] - 40.0).abs() < 0.1 && (p[1] - 30.0).abs() < 0.1,
        "{p:?}"
    );
}

#[test]
fn abort_mid_move_ends_it_without_a_latch() {
    let (r, c) = Rig::up(30, &[]);
    let other = r.client();
    home(&c);
    gcode(&c, "M104 S50").unwrap();
    gcode(&c, "G1 X20 Y20 F6000").unwrap();
    let mv = send_gcode(&c, "G1 X200 Y200 F1200");
    // Behind it, from another client: stays queued (abort keeps the queue).
    let behind = send_gcode(&other, "M114");
    r.sleep(1500);
    let p = r.toolhead();
    assert!(p[0] > 25.0 && p[0] < 190.0, "{p:?}");
    let t0 = r.clock.now();
    let a = abort(&other).unwrap();
    assert_eq!(a.running.as_deref(), Some("gcode.run"));
    assert_eq!(a.effect, AbortEffect::Signalled);
    let resp = answer(&c, mv, 5);
    let took = r.clock.elapsed(t0);
    println!(
        "machine.abort mid-move: {:.1} ms of virtual time from the request to the move's answer",
        took.as_secs_f64() * 1e3
    );
    assert!(took <= Duration::from_millis(100), "{took:?}");
    let e = resp.unwrap_err();
    assert_eq!(e.code, ErrorCode::Fault, "{e:?}");
    // Motion faults the machine (devices halted, homing lost); no latch.
    let d = c.state().unwrap();
    assert_eq!(d.summary, Summary::Faulted);
    assert_eq!(d.machine.as_ref().unwrap().homed, [false; 3]);
    assert!(d.heaters.iter().all(|h| h.target == 0.0), "{:?}", d.heaters);
    assert!(
        r.heaters_on().iter().all(|on| !on),
        "device heaters stay on"
    );
    let at = r.toolhead();
    r.sleep(500);
    assert_eq!(r.toolhead(), at, "moved after the abort");
    // The command behind it ran (refused: the machine is faulted).
    let b = answer(&other, behind, 5).unwrap_err();
    assert_eq!(b.code, ErrorCode::State, "{b:?}");
    // A recover needs no latch clearing; then normal operation.
    c.call(Call::MachineRecover).unwrap();
    wait(&c, 5, |d| d.summary == Summary::Idle);
    home(&c);
    gcode(&c, "G1 X10 F6000").unwrap();
}

#[test]
fn abort_with_nothing_running_does_nothing() {
    let (r, c) = Rig::up(31, &[]);
    home(&c);
    let a = abort(&c).unwrap();
    assert_eq!(a.running, None);
    assert_eq!(a.effect, AbortEffect::Nothing);
    // The next command is not affected.
    gcode(&c, "G1 X10 F6000").unwrap();
    assert_eq!(c.state().unwrap().summary, Summary::Idle);
    drop(r);
}

#[test]
fn abort_ends_a_heat_wait_without_a_fault() {
    let (r, c) = Rig::up(32, &[]);
    home(&c);
    let w = send_gcode(&c, "M109 S200");
    r.sleep(500);
    assert_eq!(
        c.state().unwrap().queue.running.as_deref(),
        Some("gcode.run")
    );
    let a = abort(&c).unwrap();
    assert_eq!(a.effect, AbortEffect::Signalled);
    let _ = answer(&c, w, 5);
    let d = c.state().unwrap();
    assert_eq!(d.summary, Summary::Idle, "{d:?}");
    assert!(d.heaters.iter().all(|h| h.target == 0.0), "{:?}", d.heaters);
    r.sleep(300);
    assert!(
        r.heaters_on().iter().all(|on| !on),
        "device heaters stay on"
    );
    assert_eq!(homed(&c), [true; 3]);
}

#[test]
fn abort_is_refused_during_a_job() {
    let (r, c) = Rig::up(33, &[("ring.gcode", &program(1))]);
    home(&c);
    c.call(Call::JobStart(JobStartParams {
        file: "ring.gcode".into(),
        run: None,
    }))
    .unwrap();
    let e = abort(&c).unwrap_err();
    assert_eq!(
        (e.code, e.summary),
        (ErrorCode::State, Some(Summary::Printing))
    );
    r.sleep(200);
    assert_eq!(c.state().unwrap().summary, Summary::Printing);
    c.call(Call::JobCancel).unwrap();
}

#[test]
fn abort_does_not_claim_to_end_a_reload() {
    let (r, c) = Rig::up(34, &[]);
    let other = r.client();
    r.set_next(Ok(changed()));
    let id = c.send(Call::ConfigReload);
    r.sleep(20);
    let a = abort(&other).unwrap();
    assert_eq!(a.running.as_deref(), Some("config.reload"), "{a:?}");
    assert_eq!(a.effect, AbortEffect::NotAbortable, "{a:?}");
    // The reload finishes as if nothing had happened; the machine is not
    // faulted by a stale mark and takes the next command.
    let x: ReloadResult = serde_json::from_value(answer(&c, id, 60).unwrap()).unwrap();
    assert_eq!(x.outcome, ReloadOutcome::Reloaded, "{x:?}");
    wait(&c, 10, |d| {
        d.summary == Summary::Idle && d.machine.is_some()
    });
    home(&c);
    gcode(&c, "G1 X10 F6000").unwrap();
    assert!(
        all_events(&c)
            .iter()
            .any(|e| e.contains("cannot be aborted")),
    );
}

#[test]
fn abort_during_a_reconnect_is_not_abortable() {
    let (r, c) = Rig::up(35, &[]);
    let other = r.client();
    let id = c.send(Call::SessionReconnect);
    r.sleep(20);
    let a = abort(&other).unwrap();
    assert_eq!(a.running.as_deref(), Some("session.reconnect"), "{a:?}");
    assert_eq!(a.effect, AbortEffect::NotAbortable, "{a:?}");
    answer(&c, id, 60).unwrap();
    wait(&c, 10, |d| d.summary == Summary::Idle);
    home(&c);
}

// ---- queue.clear ----

#[test]
fn queue_clear_cancels_the_waiters_and_keeps_the_running_command() {
    let (r, c) = Rig::up(40, &[("ring.gcode", &program(1))]);
    let b = r.client();
    home(&c);
    let mv = send_gcode(&c, "G1 X150 Y150 F3000");
    r.sleep(200);
    let waiting: Vec<u64> = vec![
        send_gcode(&b, "G1 X10 F6000"),
        send_gcode(&b, "M114"),
        b.send(Call::MachineHome(HomeParams::default())),
        c.send(Call::JobStart(JobStartParams {
            file: "ring.gcode".into(),
            run: None,
        })),
    ];
    r.sleep(30);
    assert_eq!(c.state().unwrap().queue.pending, 4);
    let x: QueueClearResult = serde_json::from_value(b.call(Call::QueueClear).unwrap()).unwrap();
    assert_eq!(x.dropped, 4);
    for (i, id) in waiting.iter().enumerate() {
        let who = if i == 3 { &c } else { &b };
        let e = answer(who, *id, 1).unwrap_err();
        assert_eq!(e.code, ErrorCode::Cancelled, "{e:?}");
        assert!(e.message.contains("queue.clear"), "{e:?}");
    }
    // The running move finishes normally.
    answer(&c, mv, 10).unwrap();
    let p = r.toolhead();
    assert!((p[0] - 150.0).abs() < 0.01, "{p:?}");
    // The dropped job.start no longer blocks the queue.
    let d = wait(&c, 2, |d| d.summary == Summary::Idle);
    assert_eq!(d.queue.pending, 0);
    gcode(&c, "M114").unwrap();
    // Nothing queued: nothing dropped.
    let x: QueueClearResult = serde_json::from_value(c.call(Call::QueueClear).unwrap()).unwrap();
    assert_eq!(x.dropped, 0);
}

// ---- log.get ----

/// K-638: what a link source says while it waits (the CAN bring-up
/// waiting for the devices' previous host) is in the event log.
#[test]
fn a_link_sources_wait_notice_is_in_the_event_log() {
    let (_r, c) = Rig::up(51, &[]);
    assert!(
        all_events(&c)
            .iter()
            .any(|m| m == "test: waiting for the devices' previous host"),
        "{:?}",
        all_events(&c)
    );
}

#[test]
fn log_get_pages_through_the_kept_events() {
    let (_r, c) = Rig::up(50, &[]);
    // Each unchanged reload is one event.
    for _ in 0..5 {
        reload(&c).unwrap();
    }
    let all = log(&c, None, Some(500));
    assert!(!all.more);
    assert!(all.events.len() >= 3, "{all:?}");
    assert_eq!(all.first_seq, all.events[0].seq);
    // Pages of two, in order, without gaps or repeats.
    let mut seen = Vec::new();
    let mut after = None;
    loop {
        let p = log(&c, after, Some(2));
        assert!(p.events.len() <= 2);
        seen.extend(p.events.iter().map(|e| e.seq));
        if !p.more {
            break;
        }
        after = p.events.last().map(|e| e.seq);
        assert!(seen.len() < 1000);
    }
    let want: Vec<u64> = all.events.iter().map(|e| e.seq).collect();
    assert_eq!(seen[..want.len()], want[..]);
    // Limits are clamped: 0 gives one, past the end gives none.
    assert_eq!(log(&c, None, Some(0)).events.len(), 1);
    let last = *want.last().unwrap();
    let p = log(&c, Some(last + 100), None);
    assert!(p.events.is_empty() && !p.more);
    // Default page: at most 100.
    assert!(log(&c, None, None).events.len() <= 100);
}

// ---- SIGHUP bursts ----

/// A burst of signals is one reload; a stream of refused ones does not push
/// the rest out of the event log.
#[test]
fn a_sighup_storm_leaves_the_log_alone() {
    let (r, c) = Rig::up(60, &[("ring.gcode", &program(1))]);
    home(&c);
    c.call(Call::Estop).unwrap();
    c.call(Call::MachineRecover).unwrap();
    wait(&c, 5, |d| d.summary == Summary::Idle);
    home(&c);
    c.call(Call::JobStart(JobStartParams {
        file: "ring.gcode".into(),
        run: None,
    }))
    .unwrap();
    for _ in 0..300 {
        r.handle().reload_from_signal();
    }
    r.sleep(200);
    let ev = all_events(&c);
    let sighup = ev.iter().filter(|e| e.contains("SIGHUP")).count();
    assert!(sighup <= 3, "{sighup} SIGHUP events: {ev:#?}");
    assert!(ev.iter().any(|e| e.contains("emergency stop")), "{ev:#?}");
    // Spread over three seconds: the refusals are logged at most once a
    // second.
    for _ in 0..30 {
        r.handle().reload_from_signal();
        r.sleep(100);
    }
    let ev = all_events(&c);
    let sighup = ev.iter().filter(|e| e.contains("SIGHUP")).count();
    assert!(sighup <= 8, "{sighup} SIGHUP events: {ev:#?}");
    assert!(ev.iter().any(|e| e.contains("emergency stop")), "{ev:#?}");
    c.call(Call::JobCancel).unwrap();
}

#[test]
fn a_sighup_burst_when_idle_is_one_reload() {
    let (r, c) = Rig::up(61, &[]);
    for _ in 0..50 {
        r.handle().reload_from_signal();
    }
    r.sleep(200);
    let ev = all_events(&c);
    let n = ev
        .iter()
        .filter(|e| *e == "config reload: unchanged")
        .count();
    assert!((1..=3).contains(&n), "{n} reloads: {ev:#?}");
}

// ---- a reload whose bring-up fails ----

#[test]
fn a_reload_whose_bring_up_fails_leaves_a_safe_session_less_daemon() {
    let (r, c) = Rig::up(62, &[]);
    home(&c);
    gcode(&c, "M104 S200").unwrap();
    gcode(&c, "M140 S60").unwrap();
    r.sleep(300);
    // The old device's outputs, which outlive its session.
    let thermal = r.sim.lock().unwrap().as_ref().unwrap().device(0).thermal();
    let on = || thermal.lock().unwrap().heater_on.to_vec();
    assert!(on().iter().any(|on| *on), "heating");
    // The new config applies but its bring-up fails twice (the reload's
    // own, and the first retry).
    r.fail.store(2, Ordering::SeqCst);
    r.set_next(Ok(changed()));
    let x = reload(&c).unwrap();
    assert_eq!(x.outcome, ReloadOutcome::Reloaded, "{x:?}");
    assert_eq!(x.machine, None, "{x:?}");
    let d = c.state().unwrap();
    assert_eq!(d.summary, Summary::NoDevice, "{d:?}");
    assert!(d.config.ok, "{:?}", d.config);
    assert!(d.heaters.iter().all(|h| h.target == 0.0), "{:?}", d.heaters);
    // The old machine's heaters are off on the device, and stay off.
    for _ in 0..10 {
        assert!(on().iter().all(|on| !on), "heater left on");
        r.sleep(100);
    }
    // Commands are refused with a state error, not queued forever.
    let e = gcode(&c, "M114").unwrap_err();
    assert_eq!(e.code, ErrorCode::State, "{e:?}");
    // Retry every 2 s: the first fails (same reason, nothing logged), the
    // second comes up with the new config.
    let d = wait(&c, 10, |d| d.summary == Summary::Idle);
    assert!(d.machine.is_some());
    let ev = all_events(&c);
    let failed = ev.iter().filter(|e| e.contains("bring-up failed")).count();
    assert_eq!(failed, 1, "no retry storm: {ev:#?}");
    assert!(r.heaters_on().iter().all(|on| !on));
    c.call(Call::Estop).unwrap();
    let d = wait(&c, 5, |d| d.summary == Summary::Faulted);
    assert!(d.machine.unwrap().release_in_s.unwrap() <= 300.0);
}

#[test]
fn a_failed_reload_bring_up_can_be_left_by_reload_or_reconnect() {
    let (r, c) = Rig::up(63, &[]);
    r.fail.store(1, Ordering::SeqCst);
    r.set_next(Ok(changed()));
    reload(&c).unwrap();
    assert_eq!(c.state().unwrap().summary, Summary::NoDevice);
    // Another reload (the file changed again) is accepted and brings it up.
    r.set_next(Ok(config()));
    let x = reload(&c).unwrap();
    assert_eq!(x.outcome, ReloadOutcome::Reloaded, "{x:?}");
    assert_eq!(c.state().unwrap().summary, Summary::Idle);
    home(&c);
    // Same through a reconnect.
    r.fail.store(1, Ordering::SeqCst);
    r.set_next(Ok(changed()));
    reload(&c).unwrap();
    assert_eq!(c.state().unwrap().summary, Summary::NoDevice);
    c.call_within(Call::SessionReconnect, Duration::from_secs(60))
        .unwrap();
    assert_eq!(c.state().unwrap().summary, Summary::Idle);
}

/// `config.reload` cannot end a job (refused while printing), so console
/// lines waiting beside it run as usual: each is answered exactly once and
/// the job goes on.
#[test]
fn reload_while_printing_with_console_lines_waiting() {
    let (r, c) = Rig::up(14, &[("ring.gcode", &program(1))]);
    home(&c);
    c.call(Call::JobStart(JobStartParams {
        file: "ring.gcode".into(),
        run: None,
    }))
    .unwrap();
    // Past the start's homing and heat-up: printing lines.
    let text = program(1);
    let half = text.lines().count() as u64 / 2;
    wait(&c, 600, |d| {
        d.job.as_ref().is_some_and(|j| j.read_line > half)
    });
    r.set_next(Ok(changed()));
    let line = |l: &str| Call::GcodeRun(GcodeRunParams { line: l.into() });
    let first = c.send(line("M106 S100"));
    let reload_id = c.send(Call::ConfigReload);
    let second = c.send(line("M105"));
    r.handle().reload_from_signal();
    let third = c.send(line("M114"));
    let e = c
        .wait(Some(reload_id), Duration::from_secs(60))
        .unwrap()
        .into_result()
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::State, "{e}");
    for id in [first, second, third] {
        let resp = c.wait(Some(id), Duration::from_secs(5)).expect("answered");
        resp.into_result().unwrap();
        assert!(!c.answered(id), "line {id} answered twice");
    }
    assert_eq!(c.state().unwrap().summary, Summary::Printing);
    c.call(Call::JobCancel).unwrap();
}

// ---- gcode_offset ----

/// The intake never waits on the machine lock (K-705): while a homing
/// holds it (the publisher's look grows old), `gcode_offset.adjust` is
/// answered at once, and an `estop` sent after it halts within the usual
/// bound (the homing ends on the abort flag).
#[test]
fn gcode_offset_and_estop_answered_while_a_homing_holds_the_machine() {
    let (r, c) = Rig::up(62, &[]);
    c.call(Call::MachineEnable).unwrap();
    let homing = c.send(Call::MachineHome(HomeParams::default()));
    // The homing holds the machine lock: the publisher cannot look.
    wait(&c, 30, |d| d.machine_age_s > 0.3);
    let t0 = r.clock.now();
    let u = offset(&c, false, -0.1).unwrap();
    let took = r.clock.now() - t0;
    assert_eq!(u.z, -0.1);
    assert!(
        took < Duration::from_millis(200),
        "offset answered after {took:?}"
    );
    assert!(!c.answered(homing), "the homing is still running");
    let t0 = r.clock.now();
    let e: EstopResult = serde_json::from_value(c.call(Call::Estop).unwrap()).unwrap();
    let took = r.clock.now() - t0;
    assert!(e.halted, "{e:?}");
    assert!(
        took < Duration::from_secs(1),
        "estop answered after {took:?}"
    );
    assert!(
        answer(&c, homing, 5).is_err(),
        "the homing ended by the stop"
    );
    let d = c.state().unwrap();
    assert_eq!(d.summary, Summary::Faulted, "{d:?}");
    assert_eq!(d.gcode_offset.z, -0.1);
}

fn offset(c: &LocalClient, set: bool, z: f64) -> Result<GcodeOffsetState, ApiError> {
    let p = GcodeOffsetParams {
        z: Some(z),
        ..GcodeOffsetParams::default()
    };
    c.call(if set {
        Call::GcodeOffsetSet(p)
    } else {
        Call::GcodeOffsetAdjust(p)
    })
    .map(|v| serde_json::from_value(v).unwrap())
}

/// `gcode_offset.*` is immediate (answered while a console dwell runs),
/// shows in the state document, applies at the next move, is shared with
/// the console's SET_GCODE_OFFSET, checked against max-change, and kept by
/// estop + recover, a changed-config reload and a reconnect.
#[test]
fn gcode_offset_api_state_and_session_life() {
    let (r, c) = Rig::up(61, &[]);
    home(&c);
    gcode(&c, "G1 X50 Y50 Z5 F6000").unwrap();
    let w = send_gcode(&c, "G4 S600");
    r.sleep(500);
    let u = offset(&c, false, -0.1).unwrap();
    assert_eq!(
        u,
        GcodeOffsetState {
            x: 0.0,
            y: 0.0,
            z: -0.1
        }
    );
    assert!(!c.answered(w), "the dwell is still running");
    assert_eq!(c.state().unwrap().gcode_offset.z, -0.1);
    abort(&c).unwrap();
    let _ = answer(&c, w, 5);
    gcode(&c, "G1 X60").unwrap();
    assert!((r.toolhead()[2] - 4.9).abs() < 0.01, "{:?}", r.toolhead());
    // Over the default limit: refused, nothing changed.
    let e = offset(&c, false, 0.7).unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e:?}");
    assert!(e.message.contains("max-change"), "{e:?}");
    let e = offset(&c, true, 0.5).unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e:?}");
    // The console's G-code changes the same cell.
    gcode(&c, "SET_GCODE_OFFSET Z_ADJUST=0.3").unwrap();
    assert!((c.state().unwrap().gcode_offset.z - 0.2).abs() < 1e-9);
    // estop + recover keep it.
    c.call(Call::Estop).unwrap();
    c.call(Call::MachineRecover).unwrap();
    assert!((c.state().unwrap().gcode_offset.z - 0.2).abs() < 1e-9);
    // A changed config (session ended and brought up again) keeps it.
    r.set_next(Ok(changed()));
    assert_eq!(reload(&c).unwrap().outcome, ReloadOutcome::Reloaded);
    wait(&c, 30, |d| d.summary == Summary::Idle);
    assert!((c.state().unwrap().gcode_offset.z - 0.2).abs() < 1e-9);
    c.call_within(Call::SessionReconnect, Duration::from_secs(60))
        .unwrap();
    wait(&c, 30, |d| d.summary == Summary::Idle);
    assert!((c.state().unwrap().gcode_offset.z - 0.2).abs() < 1e-9);
    // And the next move after homing carries it.
    home(&c);
    gcode(&c, "G1 X50 Y50 Z5 F6000").unwrap();
    assert!((r.toolhead()[2] - 5.2).abs() < 0.01, "{:?}", r.toolhead());
}

/// K-782: the command thread stops at `point` of `call` (just before the
/// machine read that once ran under the `eddy` or `live` lock), a thread of
/// the test starts a homing on the machine (the machine lock held by a
/// thread other than the command thread, as an actions thread would),
/// then the command goes on and waits for the machine lock. The intake,
/// which takes `eddy` and `live`, answers `estop` at once all the same.
/// With the lock order reverted the intake blocks on that std lock while
/// the command thread waits: the virtual world stops and its watchdog
/// fails the test.
fn estop_answered_while_another_thread_holds_the_machine(
    r: &Rig,
    c: &LocalClient,
    point: &'static str,
    call: Call,
) {
    let h = r.handle();
    h.pause_command_at(Some(point));
    let req = c.send(call);
    let mut polls = 0;
    while h.command_paused_at() != Some(point) {
        polls += 1;
        assert!(polls < 600, "the command did not reach {point}");
        r.sleep(100);
    }
    let m = h.machine().expect("a machine");
    let _ = m.enable();
    let hm = m.clone();
    let holder = r
        .clock
        .spawn("k782-holder", move || {
            hm.home(&[
                kiseki_config::Axis::X,
                kiseki_config::Axis::Y,
                kiseki_config::Axis::Z,
            ])
        })
        .unwrap();
    r.sleep(300);
    assert!(
        m.try_status().is_none(),
        "the homing holds the machine lock"
    );
    h.pause_command_at(None);
    r.sleep(200);
    assert!(!c.answered(req), "{point} waits for the machine lock");
    let t0 = r.clock.now();
    let e: EstopResult = serde_json::from_value(c.call(Call::Estop).unwrap()).unwrap();
    let took = r.clock.now() - t0;
    assert!(e.halted, "{e:?}");
    assert!(
        took < Duration::from_secs(1),
        "{point}: estop answered after {took:?}"
    );
    assert!(
        holder.join().unwrap().is_err(),
        "the homing ended by the stop"
    );
    // The command goes on once the stop has released the machine lock.
    let a = answer(c, req, 60);
    match point {
        "config.reload" => {
            let r: ReloadResult = serde_json::from_value(a.expect("the reload answers")).unwrap();
            let m = r.machine.as_deref().unwrap_or_default();
            assert!(m.starts_with("faulted"), "{r:?}");
        }
        "session.reconnect" => {
            a.expect("the reconnect answers");
        }
        _ => {
            a.expect_err("the command ends on the fault");
        }
    }
    assert_eq!(c.state().unwrap().summary, Summary::Faulted);
}

#[test]
fn estop_answered_while_off_all_waits_for_the_machine() {
    let (r, c) = Rig::up(63, &[]);
    estop_answered_while_another_thread_holds_the_machine(
        &r,
        &c,
        "heater.off_all",
        Call::HeaterOffAll,
    );
}

#[test]
fn estop_answered_while_job_start_waits_for_the_machine() {
    let (r, c) = Rig::up(64, &[("ring.gcode", &program(1))]);
    estop_answered_while_another_thread_holds_the_machine(
        &r,
        &c,
        "job.start",
        Call::JobStart(JobStartParams {
            file: "ring.gcode".into(),
            run: None,
        }),
    );
}

#[test]
fn estop_answered_while_reload_waits_for_the_machine() {
    let (r, c) = Rig::up(65, &[]);
    r.set_next(Ok(changed()));
    estop_answered_while_another_thread_holds_the_machine(
        &r,
        &c,
        "config.reload",
        Call::ConfigReload,
    );
}

#[test]
fn estop_answered_while_reconnect_waits_for_the_machine() {
    let (r, c) = Rig::up(66, &[]);
    estop_answered_while_another_thread_holds_the_machine(
        &r,
        &c,
        "session.reconnect",
        Call::SessionReconnect,
    );
}
