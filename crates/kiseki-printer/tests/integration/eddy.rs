// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Eddy-probe calibration through the daemon
//! (ksk-ffhm) on the simulated
//! Ender 3 with its eddy probe, in virtual time, through in-process
//! clients: the whole procedure (Z brought to the bed by
//! `machine.force_move`) ending in Z homing without a restart, an accept
//! naming an old session refused, several clients, X/Y refused during a session, abort and estop mid-sweep, and
//! `machine.disable`, `config.reload`, `session.reconnect` ending a
//! session (decision 6).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_api::{
    ApiError, Call, EddyAcceptParams, EddyAcceptResult, EddyStartResult, EddyStatusResult,
    ErrorCode, ForceMoveParams, GcodeRunParams, HomeParams, Notification, ProbeAtParams,
    ProbeAtResult, ReloadOutcome, ReloadResult, StateDoc, Summary, objects::ObjectsSubscribeParams,
};
use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_machine::sim::SimOptions;
use kiseki_printer::{Daemon, DaemonOptions, LocalClient, SimSlot};
use kiseki_time::Clock;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

/// Physical toolhead Z at which the nozzle touches the simulated bed.
const BED_Z: f64 = 0.37;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

static DIRS: AtomicU32 = AtomicU32::new(0);

/// The Ender 3 example copied into `dir` (so its saved data,
/// `printer.saved-data.kdl`, is written there), loaded as the daemon's
/// loader would: no calibration at first.
fn load(dir: &Path) -> Result<PrinterConfig, Vec<String>> {
    PrinterConfig::load(
        dir.join("printer.kdl"),
        &LoadOptions {
            board_dirs: vec![root().join("configs/boards")],
            ..Default::default()
        },
    )
    .map_err(|e| vec![e.to_string()])
}

struct Rig {
    clock: Clock,
    daemon: Option<Daemon>,
    sim: SimSlot,
    dir: PathBuf,
}

impl Rig {
    fn up(seed: u64) -> (Rig, LocalClient) {
        Rig::up_with(seed, |t| t)
    }

    /// As `up`, with the example config's text changed by `edit`.
    fn up_with(seed: u64, edit: impl FnOnce(String) -> String) -> (Rig, LocalClient) {
        let dir = std::env::temp_dir().join(format!(
            "kiseki-printer-eddy-{}-{}",
            std::process::id(),
            DIRS.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let text = std::fs::read_to_string(
            root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"),
        )
        .unwrap();
        std::fs::write(dir.join("printer.kdl"), edit(text)).unwrap();
        let cfg = load(&dir).unwrap();
        let p = cfg.eddy_probe.as_ref().unwrap();
        assert!(p.calibration.is_none() && cfg.saved_data.starts_with(&dir));
        let clock = kiseki_time::World::new(seed);
        // The bed stops the nozzle where a tap needs it to.
        let tap = p.tap.is_some();
        let (source, sim) = kiseki_printer::sim_source(SimOptions {
            eddy_probe_spec: tap.then(|| kiseki_sim::SimEddyProbeSpec {
                contact: Some(Default::default()),
                ..Default::default()
            }),
            clock: Some(clock.clone()),
            seed,
            start: Some([30.0, 25.0, 12.0]),
            bed_z: BED_Z,
            ..SimOptions::default()
        });
        let mut opts = DaemonOptions::new("printer", Ok(cfg), source, &dir);
        let d2 = dir.clone();
        opts.reload = Some(Box::new(move || load(&d2)));
        let daemon = Daemon::spawn(&clock, opts).unwrap();
        let r = Rig {
            clock,
            daemon: Some(daemon),
            sim,
            dir,
        };
        let c = r.client();
        let d = wait(&c, 30, |d| d.summary != Summary::Connecting);
        assert_eq!(d.summary, Summary::Idle, "{d:?}");
        (r, c)
    }

    fn client(&self) -> LocalClient {
        self.daemon.as_ref().unwrap().handle().client()
    }

    fn sleep(&self, ms: u64) {
        self.clock.sleep(Duration::from_millis(ms));
    }

    fn toolhead(&self) -> [f64; 3] {
        self.sim.lock().unwrap().as_ref().unwrap().toolhead()
    }

    fn motor_steps(&self) -> Vec<i64> {
        self.sim.lock().unwrap().as_ref().unwrap().motor_steps()
    }

    /// Nozzle height above the simulated bed.
    fn height(&self) -> f64 {
        self.toolhead()[2] - BED_Z
    }

    fn cal_file(&self) -> PathBuf {
        self.dir.join("printer.saved-data.kdl")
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

fn home(c: &LocalClient, axes: &[&str]) -> Result<serde_json::Value, ApiError> {
    c.call_within(
        Call::MachineHome(HomeParams {
            axes: axes.iter().map(|a| a.to_string()).collect(),
        }),
        Duration::from_secs(120),
    )
}

/// The open session's id from the state.
fn session(c: &LocalClient) -> u64 {
    c.state().unwrap().eddy.unwrap().session.unwrap().id
}

fn fz_call(mm: f64) -> Call {
    Call::MachineForceMove(ForceMoveParams {
        z: Some(mm),
        ..Default::default()
    })
}

/// `machine.force_move` of Z by `mm`.
fn fz(c: &LocalClient, mm: f64) -> Result<serde_json::Value, ApiError> {
    c.call(fz_call(mm))
}

fn accept_call(c: &LocalClient) -> Call {
    Call::EddyAccept(EddyAcceptParams {
        session: session(c),
    })
}

fn start(c: &LocalClient) -> EddyStartResult {
    serde_json::from_value(c.call(Call::EddyStart).unwrap()).unwrap()
}

/// Enabled, X and Y homed, a session open.
fn open(c: &LocalClient) -> EddyStartResult {
    c.call(Call::MachineEnable).unwrap();
    home(c, &["x", "y"]).unwrap();
    start(c)
}

/// The paper test through the daemon: down until the nozzle is within
/// 20 µm of the bed. Returns the true height.
fn paper(r: &Rig, c: &LocalClient) -> f64 {
    for step in [1.0, 0.1, 0.02] {
        while r.height() > step * 1.2 {
            fz(c, -step).unwrap();
        }
    }
    let h = r.height();
    assert!((0.0..=0.03).contains(&h), "{h}");
    h
}

fn eddy_closed(c: &LocalClient) -> Option<String> {
    let e = c.state().unwrap().eddy.unwrap();
    assert!(e.session.is_none(), "{e:?}");
    e.closed
}

#[test]
fn full_procedure_then_z_homes_without_a_restart() {
    let (r, c) = Rig::up(1);
    // No calibration: Z homing refuses.
    c.call(Call::MachineEnable).unwrap();
    home(&c, &["x", "y"]).unwrap();
    let e = home(&c, &["z"]).unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e}");
    let st: EddyStatusResult = serde_json::from_value(c.call(Call::EddyStatus).unwrap()).unwrap();
    assert!(
        st.eddy.calibrated.is_none() && st.eddy.session.is_none(),
        "{st:?}"
    );
    let s = start(&c);
    assert!(s.session < (1 << 53));
    let d = c.state().unwrap();
    let es = d.eddy.as_ref().unwrap().session.clone().unwrap();
    assert_eq!((es.id, es.step.as_str()), (s.session, "open"));
    assert!(!d.machine.unwrap().homed[2]);
    // Any distance in one force-move (no budget): up 1, down 5, up 5.
    let z0 = r.toolhead()[2];
    fz(&c, 1.0).unwrap();
    assert!((r.toolhead()[2] - z0 - 1.0).abs() < 0.01);
    fz(&c, -5.0).unwrap();
    fz(&c, 5.0).unwrap();
    assert!((r.toolhead()[2] - z0 - 1.0).abs() < 0.01);
    let h0 = paper(&r, &c);
    // Accept, watching the sweep's progress in the `calibration.eddy`
    // object.
    c.call(Call::ObjectsSubscribe(ObjectsSubscribeParams {
        select: [(
            "calibration.eddy".to_string(),
            Some(vec!["sweep".to_string()]),
        )]
        .into(),
        min_interval_s: None,
    }))
    .unwrap();
    c.take_notifications();
    let a: EddyAcceptResult = serde_json::from_value(
        c.call_within(accept_call(&c), Duration::from_secs(120))
            .unwrap(),
    )
    .unwrap();
    let mut seen = Vec::new();
    for n in c.take_notifications() {
        if let Notification::Objects(d) = n
            && let Some(i) = d
                .changed
                .get("calibration.eddy")
                .and_then(|e| e["sweep"]["index"].as_u64())
        {
            seen.push(i);
        }
    }
    println!(
        "accept: {} points, RMS {:.5} mm; sweep progress seen {seen:?}; paper height {h0:.4}",
        a.calibration.points, a.calibration.rms_mm
    );
    assert!(seen.len() >= 3, "{seen:?}");
    assert!(seen.windows(2).all(|w| w[0] <= w[1]), "{seen:?}");
    assert!(a.calibration.rms_mm < 0.005);
    assert!(r.cal_file().is_file());
    let e = c.state().unwrap().eddy.unwrap();
    assert!(
        e.session.is_none() && e.sweep.is_none() && e.closed.is_none(),
        "{e:?}"
    );
    assert!(e.last_result.as_ref().unwrap().ok);
    assert!(e.calibrated.is_some());
    // Z homes at once with the new calibration (no reload, no restart).
    home(&c, &["z"]).unwrap();
    let d = c.state().unwrap();
    assert_eq!(d.machine.as_ref().unwrap().homed, [true; 3]);
    let z = d.machine.unwrap().position[2].unwrap();
    let truth = r.height() - h0;
    assert!((z - truth).abs() < 0.01, "Z {z} true {truth}");
    // The held config took the new calibration: an unchanged reload keeps
    // the session (still homed).
    let x: ReloadResult = serde_json::from_value(
        c.call_within(Call::ConfigReload, Duration::from_secs(60))
            .unwrap(),
    )
    .unwrap();
    assert_eq!(x.outcome, ReloadOutcome::Unchanged, "{x:?}");
    assert_eq!(c.state().unwrap().machine.unwrap().homed, [true; 3]);
}

/// Force-moves sent back to back run in order, each once (queued
/// commands, no stale rule any more): the sum arrives.
#[test]
fn force_moves_queue_in_order_and_all_run() {
    let (r, c) = Rig::up(2);
    open(&c);
    let z0 = r.toolhead()[2];
    let ids: Vec<_> = [-1.0, -0.5, 0.25, -0.05]
        .iter()
        .map(|&d| c.send(fz_call(d)))
        .collect();
    for id in ids {
        c.wait(Some(id), Duration::from_secs(10))
            .unwrap()
            .into_result()
            .unwrap();
    }
    assert!((z0 - r.toolhead()[2] - 1.3).abs() < 0.01);
    assert!(c.state().unwrap().eddy.unwrap().session.is_some());
}

#[test]
fn accept_after_abort_fault_or_from_an_old_session_is_refused() {
    let (r, c) = Rig::up(5);
    open(&c);
    let old = accept_call(&c);
    // After abort.
    c.call(Call::EddyAbort).unwrap();
    assert!(eddy_closed(&c).unwrap().contains("eddy.abort"));
    let steps = r.motor_steps();
    assert_eq!(c.call(old.clone()).unwrap_err().code, ErrorCode::State);
    // From a previous session, with a new one open.
    let s2 = start(&c);
    let Call::EddyAccept(p) = &old else {
        unreachable!()
    };
    assert_ne!(p.session, s2.session);
    let e = c.call(old.clone()).unwrap_err();
    assert_eq!(e.code, ErrorCode::State, "{e}");
    assert_eq!(r.motor_steps(), steps, "nothing moved");
    assert!(c.state().unwrap().eddy.unwrap().session.is_some());
    // After a fault (estop): the session is closed with the reason.
    let cur = accept_call(&c);
    c.call(Call::Estop).unwrap();
    let why = eddy_closed(&c).unwrap();
    assert!(why.contains("emergency stop"), "{why}");
    c.call(Call::MachineRecover).unwrap();
    wait(&c, 5, |d| d.summary == Summary::Idle);
    let steps = r.motor_steps();
    assert_eq!(c.call(cur).unwrap_err().code, ErrorCode::State);
    assert_eq!(r.motor_steps(), steps, "nothing moved");
}

#[test]
fn a_second_client_continues_and_a_vanished_one_leaves_it_open() {
    let (r, c) = Rig::up(6);
    let s = open(&c);
    let other = r.client();
    let d = other.state().unwrap();
    let es = d.eddy.unwrap().session.unwrap();
    assert_eq!(es.started_by, c.id().0);
    assert_ne!(other.id(), c.id());
    // The first client goes away; nothing moves, the session stays.
    drop(c);
    let at = r.toolhead();
    r.sleep(30_000);
    assert_eq!(r.toolhead(), at);
    let d = other.state().unwrap();
    assert_eq!(d.eddy.unwrap().session.unwrap().id, s.session);
    assert!(matches!(d.machine.unwrap().state.as_str(), s if s.starts_with("ready")));
    // The second continues it.
    fz(&other, -0.5).unwrap();
    assert!((at[2] - r.toolhead()[2] - 0.5).abs() < 0.01);
    assert_eq!(session(&other), s.session);
}

#[test]
fn xy_motion_is_refused_during_a_session() {
    let (r, c) = Rig::up(7);
    open(&c);
    let steps = r.motor_steps();
    for line in [
        "G1 X10 F3000",
        "G0 Y40",
        "G28 X",
        "G28",
        "FORCE_MOVE STEPPER=stepper-z DISTANCE=1",
        "STEPPER_BUZZ STEPPER=stepper-z",
    ] {
        let e = gcode(&c, line).unwrap_err();
        assert_eq!(e.code, ErrorCode::Refused, "{line}: {e}");
        assert!(e.message.contains("X/Y must stay"), "{line}: {e}");
    }
    let e = home(&c, &["x", "y"]).unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e}");
    for p in [
        ForceMoveParams {
            x: Some(1.0),
            ..Default::default()
        },
        ForceMoveParams {
            y: Some(-1.0),
            z: Some(-0.1),
            ..Default::default()
        },
    ] {
        let e = c.call(Call::MachineForceMove(p)).unwrap_err();
        assert_eq!(e.code, ErrorCode::Refused, "{e}");
        assert!(e.message.contains("X/Y must stay"), "{e}");
    }
    // Z homing is refused while a session is open.
    let e = home(&c, &["z"]).unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e}");
    assert_eq!(r.motor_steps(), steps, "nothing moved");
    assert!(c.state().unwrap().eddy.unwrap().session.is_some());
}

/// Accept sent, then `stop` once the sweep is past its fifth point.
fn mid_sweep(r: &Rig, c: &LocalClient, stop: Call) -> (ApiError, Duration) {
    open(c);
    paper(r, c);
    let a = c.send(accept_call(c));
    let d = wait(c, 60, |d| {
        d.eddy
            .as_ref()
            .and_then(|e| e.sweep)
            .is_some_and(|s| s.index >= 5)
    });
    assert_eq!(d.eddy.unwrap().session.unwrap().step, "sweeping");
    let t0 = r.clock.now();
    c.call(stop).unwrap();
    let e = c
        .wait(Some(a), Duration::from_secs(10))
        .unwrap()
        .into_result()
        .unwrap_err();
    let took = r.clock.elapsed(t0);
    (e, took)
}

#[test]
fn machine_abort_mid_sweep_ends_it_without_a_file() {
    let (r, c) = Rig::up(8);
    let (e, took) = mid_sweep(&r, &c, Call::MachineAbort);
    println!("machine.abort mid-sweep: accept answered {took:?} later: {e}");
    assert!(took < Duration::from_millis(500), "{took:?}");
    assert!(
        matches!(e.code, ErrorCode::Fault | ErrorCode::Refused),
        "{e}"
    );
    assert!(!r.cal_file().exists());
    let d = c.state().unwrap();
    let ed = d.eddy.unwrap();
    assert!(ed.session.is_none() && ed.sweep.is_none(), "{ed:?}");
    assert!(ed.closed.unwrap().contains("eddy.accept failed"));
    assert!(!ed.last_result.unwrap().ok);
    assert!(ed.calibrated.is_none());
    assert!(!d.machine.unwrap().homed[2]);
}

#[test]
fn estop_mid_sweep_halts_and_latches() {
    let (r, c) = Rig::up(9);
    let (e, took) = mid_sweep(&r, &c, Call::Estop);
    println!("estop mid-sweep: accept answered {took:?} later: {e}");
    assert!(took < Duration::from_millis(500), "{took:?}");
    assert!(!r.cal_file().exists());
    let d = wait(&c, 5, |d| d.summary == Summary::Faulted);
    let ed = d.eddy.unwrap();
    assert!(ed.session.is_none() && ed.sweep.is_none(), "{ed:?}");
    assert!(ed.closed.unwrap().contains("emergency stop"));
    assert!(!d.machine.unwrap().homed[2]);
    // Latched: nothing but recover queues.
    assert_eq!(c.call(Call::EddyStart).unwrap_err().code, ErrorCode::State);
}

#[test]
fn disable_reload_and_reconnect_end_the_session_with_the_reason() {
    let (r, c) = Rig::up(10);
    // machine.disable: the motors are released, the session closed.
    open(&c);
    let old = accept_call(&c);
    c.call(Call::MachineDisable).unwrap();
    let why = eddy_closed(&c).unwrap();
    assert!(why.contains("machine.disable"), "{why}");
    assert!(
        c.state()
            .unwrap()
            .machine
            .unwrap()
            .state
            .starts_with("configured")
    );
    assert_eq!(c.call(old).unwrap_err().code, ErrorCode::State);
    // M84 from the console: the same.
    open(&c);
    gcode(&c, "M84").unwrap();
    assert!(eddy_closed(&c).unwrap().contains("M84"));
    // config.reload (unchanged): runs, the session ends.
    open(&c);
    let x: ReloadResult = serde_json::from_value(
        c.call_within(Call::ConfigReload, Duration::from_secs(60))
            .unwrap(),
    )
    .unwrap();
    assert_eq!(x.outcome, ReloadOutcome::Unchanged);
    assert!(eddy_closed(&c).unwrap().contains("config.reload"));
    let st: EddyStatusResult = serde_json::from_value(c.call(Call::EddyStatus).unwrap()).unwrap();
    assert!(st.eddy.session.is_none());
    // The machine's session is closed too.
    assert!(!c.state().unwrap().machine.unwrap().homed[2]);
    // session.reconnect: a new machine, the session ended.
    start(&c);
    c.call_within(Call::SessionReconnect, Duration::from_secs(60))
        .unwrap();
    let d = wait(&c, 10, |d| d.summary == Summary::Idle && d.eddy.is_some());
    let ed = d.eddy.unwrap();
    assert!(ed.session.is_none());
    assert!(
        ed.closed.clone().unwrap().contains("session.reconnect"),
        "{ed:?}"
    );
    drop(r);
}

#[test]
fn start_refuses_an_open_session() {
    let (_r, c) = Rig::up(11);
    open(&c);
    fz(&c, -1.0).unwrap();
    assert_eq!(
        c.call(Call::EddyStart).unwrap_err().code,
        ErrorCode::Refused
    );
}

/// `machine.force_move` with no distance is a bad request; one that is not
/// a number never parses; nothing moves.
#[test]
fn force_move_without_a_distance_is_a_bad_request() {
    let (r, c) = Rig::up(12);
    c.call(Call::MachineEnable).unwrap();
    let steps = r.motor_steps();
    let e = c
        .call(Call::MachineForceMove(ForceMoveParams::default()))
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::BadRequest, "{e}");
    assert_eq!(r.motor_steps(), steps);
    // Unhomed Z moves, and stays unhomed; homed X becomes unhomed.
    home(&c, &["x", "y"]).unwrap();
    c.call(Call::MachineForceMove(ForceMoveParams {
        x: Some(5.0),
        z: Some(2.0),
        ..Default::default()
    }))
    .unwrap();
    let h = c.state().unwrap().machine.unwrap().homed;
    assert_eq!(h, [false, true, false]);
    // One stepper: never with an axis, never half of the pair; what the
    // machine refuses is a refusal.
    let steps = r.motor_steps();
    let one = |stepper: Option<&str>, distance, z| {
        c.call(Call::MachineForceMove(ForceMoveParams {
            stepper: stepper.map(Into::into),
            distance,
            z,
            ..Default::default()
        }))
    };
    for bad in [
        one(Some("z"), Some(1.0), Some(1.0)),
        one(Some("z"), None, None),
        one(None, Some(1.0), None),
    ] {
        assert_eq!(bad.unwrap_err().code, ErrorCode::BadRequest);
    }
    let e = one(Some("nosuch"), Some(1.0), None).unwrap_err();
    assert!(e.to_string().contains("no stepper `nosuch`"), "{e}");
    assert_eq!(r.motor_steps(), steps);
    // A speed that is not above 0 or not finite is a bad request (the
    // JSON transport cannot carry NaN; 0 and negatives it can).
    let steps = r.motor_steps();
    for bad in [0.0, -2.0] {
        let e = c
            .call(Call::MachineForceMove(ForceMoveParams {
                z: Some(1.0),
                speed: Some(bad),
                ..ForceMoveParams::default()
            }))
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::BadRequest, "{e}");
    }
    assert_eq!(r.motor_steps(), steps);
    c.call(Call::MachineForceMove(ForceMoveParams {
        z: Some(1.0),
        speed: Some(2.0),
        ..ForceMoveParams::default()
    }))
    .unwrap();
}

/// Review finding 3: a real machine fault while the command thread is
/// idle (a lost link) closes the daemon's session through the idle
/// reconcile, naming the fault; an accept built before it is refused.
#[test]
fn a_lost_link_while_idle_closes_the_session_and_an_old_accept_is_refused() {
    let (r, c) = Rig::up(14);
    open(&c);
    let old = accept_call(&c);
    let sim = r.sim.lock().unwrap().take().unwrap();
    sim.stop();
    wait(&c, 10, |d| d.summary == Summary::Faulted);
    let d = wait(&c, 10, |d| {
        d.eddy.as_ref().is_some_and(|e| e.session.is_none())
    });
    let why = d.eddy.unwrap().closed.unwrap();
    assert!(
        why.contains("the machine faulted") && why.contains("link"),
        "{why}"
    );
    let e = c.call(old).unwrap_err();
    assert_eq!(e.code, ErrorCode::State, "{e}");
}

/// PROPOSED (review of slice 1, 4(a)): `job.start` is refused `state`
/// while a calibration session is open; nothing is switched on.
#[test]
fn job_start_is_refused_during_a_session() {
    let (r, c) = Rig::up(15);
    open(&c);
    std::fs::write(r.dir.join("j.gcode"), "M104 S200\nG28\nG1 X10 F3000\n").unwrap();
    let e = c
        .call(Call::JobStart(kiseki_api::JobStartParams {
            file: "j.gcode".into(),
            run: None,
        }))
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::State, "{e}");
    assert!(e.message.contains("calibration session"), "{e}");
    let d = c.state().unwrap();
    assert!(d.job.is_none() && d.eddy.unwrap().session.is_some());
    assert!(d.heaters.iter().all(|h| h.target == 0.0), "{:?}", d.heaters);
}

/// Unchecked in the review (6a): a calibration whose file cannot be
/// written leaves the machine, the file and the held config on the old
/// state (an unchanged reload afterwards); and when the file is written
/// but the config no longer loads, the accept says so and the next
/// reload that loads brings the new calibration up from the file.
#[test]
fn accept_keeps_file_machine_and_held_config_in_step() {
    use std::os::unix::fs::PermissionsExt;
    let (r, c) = Rig::up(16);
    open(&c);
    paper(&r, &c);
    let perm = |m| std::fs::set_permissions(&r.dir, std::fs::Permissions::from_mode(m)).unwrap();
    perm(0o555);
    let writable = std::fs::File::create(r.dir.join("probe.tmp")).is_ok();
    if writable {
        perm(0o755);
        eprintln!("skipped the write failure: the directory stays writable (root?)");
    } else {
        let e = c
            .call_within(accept_call(&c), Duration::from_secs(120))
            .unwrap_err();
        perm(0o755);
        assert!(e.message.contains("writing"), "{e}");
        assert!(!r.cal_file().exists());
        let ed = c.state().unwrap().eddy.unwrap();
        assert!(ed.calibrated.is_none() && ed.session.is_none(), "{ed:?}");
        assert!(!ed.last_result.unwrap().ok);
        let x: ReloadResult = serde_json::from_value(
            c.call_within(Call::ConfigReload, Duration::from_secs(60))
                .unwrap(),
        )
        .unwrap();
        assert_eq!(x.outcome, ReloadOutcome::Unchanged, "{x:?}");
        wait(&c, 30, |d| d.summary == Summary::Idle);
        open(&c);
        paper(&r, &c);
    }
    // The file is written but the config does not load any more.
    let good = std::fs::read_to_string(r.dir.join("printer.kdl")).unwrap();
    std::fs::write(
        r.dir.join("printer.kdl"),
        format!("{good}\nnot-a-node-kiseki-knows\n"),
    )
    .unwrap();
    let a: EddyAcceptResult = serde_json::from_value(
        c.call_within(accept_call(&c), Duration::from_secs(120))
            .unwrap(),
    )
    .unwrap();
    assert!(r.cal_file().is_file());
    assert!(
        a.output.iter().any(|l| l.contains("does not load now")),
        "{:?}",
        a.output
    );
    std::fs::write(r.dir.join("printer.kdl"), good).unwrap();
    let x: ReloadResult = serde_json::from_value(
        c.call_within(Call::ConfigReload, Duration::from_secs(60))
            .unwrap(),
    )
    .unwrap();
    assert_eq!(x.outcome, ReloadOutcome::Reloaded, "{x:?}");
    let d = wait(&c, 30, |d| d.summary == Summary::Idle && d.eddy.is_some());
    let cal = d.eddy.unwrap().calibrated.unwrap();
    assert_eq!(cal.points, a.calibration.points);
}

/// Z homing in place (no `xy-position`, review ksk-k3gr item 6): the
/// daemon's calibration still starts at `calibration-xy`, and the Z
/// homing after the sweep runs in place there (the coil is over the bed),
/// moving neither X nor Y.
#[test]
fn in_place_config_calibrates_at_calibration_xy_and_homes_there() {
    let (r, c) = Rig::up_with(11, |t| {
        let t = t.replacen("        xy-position 117.5 117.5\n", "", 1);
        let t = t.replacen(
            "    sample-rate 250\n",
            "    sample-rate 250\n    calibration-xy 117.5 117.5\n",
            1,
        );
        // The bed mesh and `probing` need `xy-position`: drop them.
        let cut = t.find("// Bed mesh with the eddy probe").unwrap();
        t[..cut].to_string()
    });
    c.call(Call::MachineEnable).unwrap();
    home(&c, &["x", "y"]).unwrap();
    start(&c);
    let t = r.toolhead();
    assert!(
        (t[0] - 117.5).abs() < 0.01 && (t[1] - 117.5).abs() < 0.01,
        "{t:?}"
    );
    let h0 = paper(&r, &c);
    c.call_within(accept_call(&c), Duration::from_secs(120))
        .unwrap();
    let steps = r.motor_steps();
    home(&c, &["z"]).unwrap();
    let after = r.motor_steps();
    assert_eq!((steps[0], steps[1]), (after[0], after[1]), "X/Y moved");
    let d = c.state().unwrap();
    assert_eq!(d.machine.as_ref().unwrap().homed, [true; 3]);
    let z = d.machine.unwrap().position[2].unwrap();
    assert!((z - (r.height() - h0)).abs() < 0.01, "Z {z}");
}

/// `eddy.status` carries the device's poll timing (the simulator's
/// own poll period) and, with the nozzle far above the bed, the far reading and the
/// advice to check a numeric height before homing Z (slice 6 gap round).
#[test]
fn status_reports_poll_timing_and_far_advice() {
    let (_r, c) = Rig::up(1);
    c.call(Call::MachineEnable).unwrap();
    let st: EddyStatusResult = serde_json::from_value(c.call(Call::EddyStatus).unwrap()).unwrap();
    let p = st.polls.clone().expect("poll timing");
    assert!(p.polls > 0 && p.interval_max_us == 1090, "{st:?}");
    assert!(st.polls_error.is_none(), "{st:?}");
    assert!(
        st.output
            .iter()
            .any(|l| l.starts_with("  eddy probe polls with data since")),
        "{:?}",
        st.output
    );
    fz(&c, 40.0).unwrap();
    let st: EddyStatusResult = serde_json::from_value(c.call(Call::EddyStatus).unwrap()).unwrap();
    let far = st
        .output
        .iter()
        .position(|l| l.starts_with("  reading: far (amplitude-high): "))
        .unwrap_or_else(|| panic!("no far reading: {:?}", st.output));
    assert!(
        st.output[far + 1].contains("check that a numeric height appears here"),
        "{:?}",
        st.output
    );
}

/// A homing by tap corrects the probe: the homing's output, `eddy.status`
/// and `calibration.eddy` say by how much, until Z homes by scan.
#[test]
fn the_correction_of_a_tap_is_shown_while_it_is_in_force() {
    let (r, c) = Rig::up_with(1, |t| {
        t.replace(
            "    home-trigger-height 2 ",
            "    tap\n    home-trigger-height 2 ",
        )
    });
    open(&c);
    paper(&r, &c);
    c.call_within(accept_call(&c), Duration::from_secs(120))
        .unwrap();
    let chip = r.sim.lock().unwrap().as_ref().unwrap().eddy_probe();
    chip.unwrap().lock().unwrap().spec.f_far -= 2000.0;
    let status = || -> EddyStatusResult {
        serde_json::from_value(c.call(Call::EddyStatus).unwrap()).unwrap()
    };
    let told = c
        .call_within(
            Call::GcodeRun(GcodeRunParams {
                line: "HOME_AXIS Z METHOD=tap".into(),
            }),
            Duration::from_secs(120),
        )
        .unwrap()
        .to_string();
    assert!(
        told.contains("eddy probe readings corrected: -0."),
        "{told}"
    );
    let st = status();
    println!("{:#?}", st.output);
    let k = st.eddy.correction.unwrap();
    assert_eq!(k.at_mm, 2.5);
    assert!((-0.25..-0.1).contains(&k.offset_mm), "{k:?}");
    assert!((0.85..0.95).contains(&k.scale), "{k:?}");
    let line = st
        .output
        .iter()
        .find(|l| l.starts_with("  corrected by the homing tap: -0."));
    assert!(line.is_some(), "{:?}", st.output);
    // The nozzle ends 3 mm above the bed, and the coil sits at its tip.
    let read = st.eddy.last_reading.unwrap();
    assert!((read.height_mm.unwrap() - 3.0).abs() < 0.02, "{read:?}");
    assert!(read.text.contains("; corrected 3.0"), "{read:?}");
    assert_eq!(c.state().unwrap().eddy.unwrap().correction, Some(k));

    // `probe.at` by tap: the result says so, and an unknown method runs
    // nothing.
    let at = |method: &str| {
        let p = ProbeAtParams {
            x: 100.0,
            y: 100.0,
            method: Some(method.into()),
        };
        c.call_within(Call::ProbeAt(p), Duration::from_secs(120))
    };
    let p: ProbeAtResult = serde_json::from_value(at("tap").unwrap()).unwrap();
    assert_eq!((p.kind.as_str(), p.samples.len()), ("tap", 3), "{p:?}");
    assert_eq!((p.nozzle, p.probe), ([100.0; 2], [100.0; 2]));
    assert!(p.z.abs() < 0.01, "{p:?}");
    let e = at("static").unwrap_err();
    assert_eq!(e.code, ErrorCode::BadRequest, "{e:?}");

    home(&c, &["z"]).unwrap();
    let st = status();
    assert_eq!(st.eddy.correction, None);
    assert!(
        !st.output.iter().any(|l| l.contains("corrected")),
        "{:?}",
        st.output
    );
    assert_eq!(c.state().unwrap().eddy.unwrap().correction, None);

    // A tap that fails: its reason is in the event log, and Z stays homed.
    let chip = r.sim.lock().unwrap().as_ref().unwrap().eddy_probe();
    chip.unwrap().lock().unwrap().spec.f_far += 5500.0;
    let tap = Call::GcodeRun(GcodeRunParams {
        line: "HOME_AXIS Z METHOD=tap".into(),
    });
    c.call_within(tap, Duration::from_secs(120)).unwrap_err();
    let failed = |c: &LocalClient| {
        let p = kiseki_api::LogGetParams::default();
        let log: kiseki_api::LogResult =
            serde_json::from_value(c.call(Call::LogGet(p)).unwrap()).unwrap();
        let lines = log.events.into_iter().map(|e| e.message);
        lines
            .filter(|m| m.starts_with("homing Z by tap failed: "))
            .collect::<Vec<_>>()
    };
    wait(&c, 10, |_| !failed(&c).is_empty());
    let lines = failed(&c);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("lowest Z"), "{lines:?}");
    assert_eq!(c.state().unwrap().machine.unwrap().homed, [true; 3]);
}

/// Measuring the tap's sensitivity and saving it, then a live Z offset:
/// both are in the saved data and in the state document, and the G-code
/// position stays while the offset goes to 0.
#[test]
fn the_taps_sensitivity_and_a_live_offset_are_saved() {
    let (r, c) = Rig::up_with(1, |t| {
        t.replace(
            "    home-trigger-height 2 ",
            "    tap\n    home-trigger-height 2 ",
        )
    });
    let long = Duration::from_secs(400);
    let tap = || c.state().unwrap().eddy.unwrap().tap.unwrap();
    let z = || {
        r.sim
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .nozzle_gap()
            .unwrap()
    };
    let refused = |call: Call, what: &str| {
        let e = c.call_within(call, long).unwrap_err();
        assert!(e.message.contains(what), "{what}: {e:?}");
    };
    open(&c);
    paper(&r, &c);
    c.call_within(accept_call(&c), long).unwrap();
    refused(Call::EddySensitivity, "home X, Y and Z first");
    refused(Call::EddySensitivityApply, "eddy.sensitivity first");
    home(&c, &["z"]).unwrap();
    gcode(&c, "SET_GCODE_OFFSET Z=0.1").unwrap();
    refused(Call::EddyOffsetApply, "not last homed by tap");

    let m: kiseki_api::EddySensitivityResult =
        serde_json::from_value(c.call_within(Call::EddySensitivity, long).unwrap()).unwrap();
    println!("{:#?}", m.output);
    let hz = m.measured.recommended_hz;
    assert_ne!(hz, 800.0);
    assert_eq!(tap().measured, Some(m.measured));
    assert_eq!(tap().sensitivity_hz, 800.0);
    c.call(Call::EddySensitivityApply).unwrap();
    assert_eq!(tap().sensitivity_hz, hz);

    let run = |line: &str| {
        c.call_within(Call::GcodeRun(GcodeRunParams { line: line.into() }), long)
            .unwrap()
            .to_string()
    };
    run("HOME_AXIS Z METHOD=tap");
    let homed = tap().homed.unwrap();
    assert!(homed.samples == 3 && homed.taps >= 3 && homed.pressed > 0.0);
    run("G1 Z0.3 F300");
    run("M400");
    let (before, at) = (z(), run("M114"));
    let s: kiseki_api::EddySavedResult =
        serde_json::from_value(c.call(Call::EddyOffsetApply).unwrap()).unwrap();
    println!("{:#?}", s.output);
    assert!((s.value - 0.1).abs() < 1e-9);
    assert_eq!(z(), before);
    // The G-code position too, within a half microstep.
    let z_of = |t: &str| t.split_once("Z:").unwrap().1[..5].parse::<f64>().unwrap();
    assert!((z_of(&run("M114")) - z_of(&at)).abs() < 0.0025);
    assert_eq!(c.state().unwrap().gcode_offset.z, 0.0);
    // The same G-code Z is the same height, now and after homing again.
    for again in [false, true] {
        if again {
            run("HOME_AXIS Z METHOD=tap");
        }
        run("G1 Z2 F300");
        run("G1 Z0.3 F300");
        run("M400");
        assert!((z() - before).abs() < 0.005, "{again}: {} {before}", z());
    }
    refused(Call::EddyOffsetApply, "no live Z offset");
    // A reload reads both from the file.
    c.call_within(Call::ConfigReload, long).unwrap();
    wait(&c, 60, |d| d.eddy.is_some());
    assert_eq!((tap().sensitivity_hz, tap().adjust_mm), (hz, 0.1));
}
