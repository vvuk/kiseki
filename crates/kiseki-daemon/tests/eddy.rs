// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Eddy-probe calibration through the daemon
//! (`docs/eddy-calibration-daemon-proposal.md`, ksk-ffhm) on the simulated
//! Ender 3 with its eddy probe, in virtual time, through in-process
//! clients: the whole procedure ending in Z homing without a restart, the
//! stale-jog rule (duplicate, queued, slow pickup, old views), several
//! clients, X/Y refused during a session, abort and estop mid-sweep, and
//! `machine.disable`, `config.reload`, `session.reconnect` ending a
//! session (decision 6).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_api::{
    ApiError, Call, EddyAcceptParams, EddyAcceptResult, EddyJogParams, EddyJogResult,
    EddyResetJogParams, EddyStartResult, EddyStatusResult, ErrorCode, GcodeRunParams, HomeParams,
    Notification, ReloadOutcome, ReloadResult, StateDoc, Summary, Topic, TopicsParams,
};
use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_daemon::{Daemon, DaemonOptions, LocalClient, SimSlot};
use kiseki_machine::sim::SimOptions;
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

/// The Ender 3 example copied into `dir` (so its calibration file,
/// `printer.eddy-probe.kdl`, is written there), loaded as the daemon's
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
            "kiseki-daemon-eddy-{}-{}",
            std::process::id(),
            DIRS.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let text =
            std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini.kdl")).unwrap();
        std::fs::write(dir.join("printer.kdl"), edit(text)).unwrap();
        let cfg = load(&dir).unwrap();
        let p = cfg.eddy_probe.as_ref().unwrap();
        assert!(p.calibration.is_none() && p.calibration_file.starts_with(&dir));
        let clock = kiseki_time::World::new(seed);
        let (source, sim) = kiseki_daemon::sim_source(SimOptions {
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

    fn handle(&self) -> kiseki_daemon::DaemonHandle {
        self.daemon.as_ref().unwrap().handle()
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
        self.dir.join("printer.eddy-probe.kdl")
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

/// The open session's (id, jogs) from the state.
fn session(c: &LocalClient) -> (u64, u32) {
    let s = c.state().unwrap().eddy.unwrap().session.unwrap();
    (s.id, s.jogs)
}

fn jog_call(c: &LocalClient, mm: f64) -> Call {
    let (session, jogs) = session(c);
    Call::EddyJog(EddyJogParams { mm, session, jogs })
}

fn jog(c: &LocalClient, mm: f64) -> Result<EddyJogResult, ApiError> {
    c.call(jog_call(c, mm))
        .map(|v| serde_json::from_value(v).unwrap())
}

/// An `eddy.reset-jog` built from the state as it is now.
fn reset_call(c: &LocalClient, confirm: &str) -> Call {
    let e = c.state().unwrap().eddy.unwrap();
    Call::EddyResetJog(EddyResetJogParams {
        confirm: confirm.into(),
        session: e.session.as_ref().map(|s| s.id),
        jogs: e.session.as_ref().map(|s| s.jogs),
        down: e.budget.down,
        up: e.budget.up,
    })
}

fn budget(c: &LocalClient) -> (f64, f64) {
    let b = c.state().unwrap().eddy.unwrap().budget;
    (b.down, b.up)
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
            jog(c, -step).unwrap();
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
    assert_eq!(s.jogs, 0);
    assert!(s.session < (1 << 53));
    let d = c.state().unwrap();
    let es = d.eddy.as_ref().unwrap().session.clone().unwrap();
    assert_eq!((es.id, es.jogs, es.step.as_str()), (s.session, 0, "open"));
    assert!(!d.machine.unwrap().homed[2]);
    // The first jog goes up.
    let z0 = r.toolhead()[2];
    let j = jog(&c, 1.0).unwrap();
    assert_eq!(j.jogs, 1);
    assert!((r.toolhead()[2] - z0 - 1.0).abs() < 0.01);
    let h0 = paper(&r, &c);
    // Accept, watching the sweep's progress on the state topic.
    c.call(Call::Subscribe(TopicsParams {
        topics: vec![Topic::State],
    }))
    .unwrap();
    c.take_notifications();
    let (session, jogs) = session(&c);
    let a: EddyAcceptResult = serde_json::from_value(
        c.call_within(
            Call::EddyAccept(EddyAcceptParams { session, jogs }),
            Duration::from_secs(120),
        )
        .unwrap(),
    )
    .unwrap();
    let mut seen = Vec::new();
    for n in c.take_notifications() {
        if let Notification::State(d) = n
            && let Some(sw) = d.eddy.and_then(|e| e.sweep)
        {
            seen.push(sw.index);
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

#[test]
fn a_duplicated_jog_runs_once() {
    let (r, c) = Rig::up(2);
    open(&c);
    let call = jog_call(&c, 1.0);
    let z0 = r.toolhead()[2];
    let a = c.send(call.clone());
    let b = c.send(call);
    let ra = c
        .wait(Some(a), Duration::from_secs(10))
        .unwrap()
        .into_result();
    let rb = c
        .wait(Some(b), Duration::from_secs(10))
        .unwrap()
        .into_result();
    assert!(ra.is_ok(), "{ra:?}");
    let e = rb.unwrap_err();
    assert!(matches!(e.code, ErrorCode::Busy | ErrorCode::Stale), "{e}");
    assert!((r.toolhead()[2] - z0 - 1.0).abs() < 0.01, "moved once");
    // The same request again after the first ran: stale.
    let (session, _) = session(&c);
    let e = c
        .call(Call::EddyJog(EddyJogParams {
            mm: 1.0,
            session,
            jogs: 0,
        }))
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Stale, "{e}");
    assert!((r.toolhead()[2] - z0 - 1.0).abs() < 0.01, "moved once");
}

#[test]
fn a_jog_with_anything_running_or_queued_is_refused() {
    let (r, c) = Rig::up(3);
    open(&c);
    let steps = r.motor_steps();
    // Running: a dwell on the command thread.
    let call = jog_call(&c, -0.5);
    let d = c.send(Call::GcodeRun(GcodeRunParams {
        line: "G4 P2000".into(),
    }));
    r.sleep(100);
    let e = c.call(call.clone()).unwrap_err();
    assert_eq!(e.code, ErrorCode::Busy, "{e}");
    c.wait(Some(d), Duration::from_secs(10)).unwrap();
    // Queued: the command thread holds off; a status waits in the queue.
    let h = r.handle();
    h.hold_take(true);
    let st = c.send(Call::EddyStatus);
    r.sleep(10);
    let e = c.call(call.clone()).unwrap_err();
    assert_eq!(e.code, ErrorCode::Busy, "{e}");
    h.hold_take(false);
    c.wait(Some(st), Duration::from_secs(10)).unwrap();
    assert_eq!(r.motor_steps(), steps, "nothing moved");
    // The same view, now on an empty queue, runs.
    c.call(call).unwrap();
    assert_ne!(r.motor_steps(), steps);
}

#[test]
fn a_jog_picked_up_after_more_than_1_s_is_stale() {
    let (r, c) = Rig::up(4);
    open(&c);
    let h = r.handle();
    let steps = r.motor_steps();
    h.hold_take(true);
    let id = c.send(jog_call(&c, -0.5));
    r.sleep(1100);
    h.hold_take(false);
    let e = c
        .wait(Some(id), Duration::from_secs(10))
        .unwrap()
        .into_result()
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Stale, "{e}");
    assert!(e.message.contains("waited"), "{e}");
    assert_eq!(r.motor_steps(), steps, "nothing moved");
    // The count did not move: the same view within the bound runs.
    h.hold_take(true);
    let id = c.send(jog_call(&c, -0.5));
    r.sleep(900);
    h.hold_take(false);
    c.wait(Some(id), Duration::from_secs(10))
        .unwrap()
        .into_result()
        .unwrap();
}

#[test]
fn jogs_after_abort_fault_or_from_an_old_session_are_stale() {
    let (r, c) = Rig::up(5);
    open(&c);
    let old = jog_call(&c, -0.5);
    // After abort.
    c.call(Call::EddyAbort).unwrap();
    assert!(eddy_closed(&c).unwrap().contains("eddy.abort"));
    let steps = r.motor_steps();
    assert_eq!(c.call(old.clone()).unwrap_err().code, ErrorCode::Stale);
    // From a previous session, with a new one open.
    let s2 = start(&c);
    let Call::EddyJog(mut p) = old.clone() else {
        unreachable!()
    };
    assert_ne!(p.session, s2.session);
    p.jogs = 0;
    assert_eq!(
        c.call(Call::EddyJog(p.clone())).unwrap_err().code,
        ErrorCode::Stale
    );
    // An accept from the old session too.
    let e = c
        .call(Call::EddyAccept(EddyAcceptParams {
            session: p.session,
            jogs: 0,
        }))
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Stale);
    assert_eq!(r.motor_steps(), steps, "nothing moved");
    // After a fault (estop): the session is closed with the reason.
    let cur = jog_call(&c, -0.5);
    c.call(Call::Estop).unwrap();
    let why = eddy_closed(&c).unwrap();
    assert!(why.contains("emergency stop"), "{why}");
    c.call(Call::MachineRecover).unwrap();
    wait(&c, 5, |d| d.summary == Summary::Idle);
    let steps = r.motor_steps();
    assert_eq!(c.call(cur).unwrap_err().code, ErrorCode::Stale);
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
    let old = jog_call(&c, -0.5);
    // The first client goes away; nothing moves, the session stays.
    drop(c);
    let at = r.toolhead();
    r.sleep(30_000);
    assert_eq!(r.toolhead(), at);
    let d = other.state().unwrap();
    assert_eq!(d.eddy.unwrap().session.unwrap().id, s.session);
    assert!(matches!(d.machine.unwrap().state.as_str(), s if s.starts_with("ready")));
    // The second continues it.
    other.call(old.clone()).unwrap();
    assert!((at[2] - r.toolhead()[2] - 0.5).abs() < 0.01);
    // The first's old view is now stale.
    assert_eq!(other.call(old).unwrap_err().code, ErrorCode::Stale);
}

#[test]
fn xy_motion_is_refused_during_a_session() {
    let (r, c) = Rig::up(7);
    open(&c);
    let steps = r.motor_steps();
    for line in ["G1 X10 F3000", "G0 Y40", "G28 X", "G28"] {
        let e = gcode(&c, line).unwrap_err();
        assert_eq!(e.code, ErrorCode::Refused, "{line}: {e}");
        assert!(e.message.contains("X/Y must stay"), "{line}: {e}");
    }
    let e = home(&c, &["x", "y"]).unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e}");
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
    let (session, jogs) = session(c);
    let a = c.send(Call::EddyAccept(EddyAcceptParams { session, jogs }));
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
    let old = jog_call(&c, -0.5);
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
    assert_eq!(c.call(old).unwrap_err().code, ErrorCode::Stale);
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
    // The machine's session is closed too: a jog is refused by it.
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
fn reset_jog_needs_the_confirmation_and_start_refuses_an_open_session() {
    let (_r, c) = Rig::up(11);
    open(&c);
    jog(&c, -1.0).unwrap();
    let e = c.call(reset_call(&c, "")).unwrap_err();
    assert_eq!(e.code, ErrorCode::BadRequest);
    assert_eq!(
        c.call(Call::EddyStart).unwrap_err().code,
        ErrorCode::Refused
    );
    let v = c.call(reset_call(&c, "nozzle-clear")).unwrap();
    assert_eq!(v["down"], 1.0);
    let b = c.state().unwrap().eddy.unwrap().budget;
    assert_eq!((b.down, b.up), (0.0, 0.0));
}

/// Review finding 1: a reset queued behind a jog its sender never saw is
/// refused `busy` at intake (the budget stays), and the same reset sent
/// again after a further descent is `stale` (session count and budget).
#[test]
fn a_reset_behind_a_jog_is_busy_and_a_resent_one_is_stale() {
    let (r, c) = Rig::up(12);
    open(&c);
    let other = r.client();
    jog(&c, -1.0).unwrap();
    let h = r.handle();
    h.hold_take(true);
    let reset = reset_call(&other, "nozzle-clear");
    let j = c.send(jog_call(&c, -1.0));
    let rs = other.send(reset.clone());
    r.sleep(10);
    h.hold_take(false);
    c.wait(Some(j), Duration::from_secs(10))
        .unwrap()
        .into_result()
        .unwrap();
    let e = other
        .wait(Some(rs), Duration::from_secs(10))
        .unwrap()
        .into_result()
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Busy, "{e}");
    assert_eq!(budget(&c), (2.0, 0.0), "the budget stays");
    // The same reset again, now on an empty queue after a further jog.
    jog(&c, -1.0).unwrap();
    let e = other.call(reset).unwrap_err();
    assert_eq!(e.code, ErrorCode::Stale, "{e}");
    assert_eq!(budget(&c), (3.0, 0.0), "the budget stays");
    // Built from the view now, it runs, and counts: a jog built before it
    // is stale.
    let old_jog = jog_call(&c, -0.5);
    let v = c.call(reset_call(&c, "nozzle-clear")).unwrap();
    assert_eq!(v["down"], 3.0);
    assert_eq!(budget(&c), (0.0, 0.0));
    let steps = r.motor_steps();
    assert_eq!(c.call(old_jog).unwrap_err().code, ErrorCode::Stale);
    assert_eq!(r.motor_steps(), steps, "nothing moved");
}

/// The reset's budget guard alone (a reset whose session view is current
/// but whose budget is not), the 1 s pickup bound, and a reset with no
/// session open: guarded by the budget, and by the session (a reset built
/// with no session is stale once one is open).
#[test]
fn reset_jog_is_guarded_by_budget_pickup_and_session() {
    let (r, c) = Rig::up(13);
    open(&c);
    jog(&c, -1.0).unwrap();
    let Call::EddyResetJog(mut p) = reset_call(&c, "nozzle-clear") else {
        unreachable!()
    };
    p.down = 0.5;
    let e = c.call(Call::EddyResetJog(p)).unwrap_err();
    assert_eq!(e.code, ErrorCode::Stale, "{e}");
    assert!(e.message.contains("budget"), "{e}");
    // Picked up after more than 1 s.
    let h = r.handle();
    h.hold_take(true);
    let id = c.send(reset_call(&c, "nozzle-clear"));
    r.sleep(1100);
    h.hold_take(false);
    let e = c
        .wait(Some(id), Duration::from_secs(10))
        .unwrap()
        .into_result()
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Stale, "{e}");
    assert!(e.message.contains("waited"), "{e}");
    assert_eq!(budget(&c), (1.0, 0.0));
    // No session: the machine layer keeps the budget past the session
    // (Z unhomed); a reset built with no session runs once.
    c.call(Call::EddyAbort).unwrap();
    let none = reset_call(&c, "nozzle-clear");
    let Call::EddyResetJog(np) = &none else {
        unreachable!()
    };
    assert_eq!(np.session, None);
    c.call(none.clone()).unwrap();
    assert_eq!(budget(&c), (0.0, 0.0));
    // A view with a session while none is open is stale.
    let Call::EddyResetJog(mut q) = reset_call(&c, "nozzle-clear") else {
        unreachable!()
    };
    q.session = Some(1);
    q.jogs = Some(0);
    assert_eq!(
        c.call(Call::EddyResetJog(q)).unwrap_err().code,
        ErrorCode::Stale
    );
    // One built with no session is stale once a session is open.
    let none = reset_call(&c, "nozzle-clear");
    start(&c);
    let e = c.call(none).unwrap_err();
    assert_eq!(e.code, ErrorCode::Stale, "{e}");
}

/// Review finding 3: a real machine fault while the command thread is
/// idle (a lost link) closes the daemon's session through the idle
/// reconcile, naming the fault; a jog built before it is stale.
#[test]
fn a_lost_link_while_idle_closes_the_session_and_old_jogs_are_stale() {
    let (r, c) = Rig::up(14);
    open(&c);
    let old = jog_call(&c, -0.5);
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
    assert!(matches!(e.code, ErrorCode::Stale | ErrorCode::State), "{e}");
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
        let (session, jogs) = session(&c);
        let e = c
            .call_within(
                Call::EddyAccept(EddyAcceptParams { session, jogs }),
                Duration::from_secs(120),
            )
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
    let (session, jogs) = session(&c);
    let a: EddyAcceptResult = serde_json::from_value(
        c.call_within(
            Call::EddyAccept(EddyAcceptParams { session, jogs }),
            Duration::from_secs(120),
        )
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
    let (session, jogs) = session(&c);
    c.call_within(
        Call::EddyAccept(EddyAcceptParams { session, jogs }),
        Duration::from_secs(120),
    )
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
