// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Review fixes of slice 2 (ksk-dbvq), in virtual time on the simulated
//! printer: a failed daemon thread halts the machine (heaters off) and
//! hands over to the process's exit hook; the emergency-stop latch and
//! faults the board held survive a daemon restart (`latch_file`); an
//! estop with no machine is logged and answered as pending.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_api::{
    Call, EstopResult, GcodeRunParams, HomeParams, Level, Notification, StateDoc, Summary, Topic,
    TopicsParams,
};
use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_daemon::{Daemon, DaemonOptions, LocalClient, SimSlot};
use kiseki_machine::sim::SimOptions;
use kiseki_proto::{Fault, FaultCode, FaultSource, Severity};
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
            root().join("printers/ender3-skr-mini.kdl"),
            &LoadOptions {
                board_dirs: vec![root().join("boards")],
            },
        )
        .unwrap(),
    )
}

static DIRS: AtomicU32 = AtomicU32::new(0);

fn temp_dir() -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "kiseki-daemon-fatal-{}-{}",
        std::process::id(),
        DIRS.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// One daemon run on its own world; `dir` (and its latch file) may be
/// shared by consecutive runs, as a restart of the process would.
struct Rig {
    clock: Clock,
    daemon: Option<Daemon>,
    sim: SimSlot,
    fatal: Arc<Mutex<Vec<String>>>,
}

impl Rig {
    fn new(seed: u64, dir: &Path, boot_fault: Option<Fault>) -> Rig {
        let clock = kiseki_time::World::new(seed);
        let (source, sim) = kiseki_daemon::sim_source(SimOptions {
            clock: Some(clock.clone()),
            seed,
            start: Some([100.0, 100.0, 10.0]),
            boot_fault: boot_fault.map(|f| vec![vec![f]]).unwrap_or_default(),
            ..SimOptions::default()
        });
        let mut opts = DaemonOptions::new("ender3-skr-mini", Ok(config()), source, dir);
        opts.latch_file = Some(dir.join("estop-latched"));
        let fatal: Arc<Mutex<Vec<String>>> = Arc::default();
        let f = fatal.clone();
        opts.on_fatal = Some(Arc::new(move |t: &str| {
            f.lock().unwrap().push(t.to_string())
        }));
        let daemon = Daemon::spawn(&clock, opts).unwrap();
        Rig {
            clock,
            daemon: Some(daemon),
            sim,
            fatal,
        }
    }

    fn client(&self) -> LocalClient {
        self.daemon.as_ref().unwrap().handle().client()
    }

    fn sleep(&self, ms: u64) {
        self.clock.sleep(Duration::from_millis(ms));
    }

    fn heater_on(&self) -> bool {
        let g = self.sim.lock().unwrap();
        let Some(s) = g.as_ref() else { return false };
        let th = s.device(0).thermal();
        th.lock().unwrap().heater_on.iter().any(|on| *on)
    }

    /// Ends the run as a process exit would end it: the daemon shuts down.
    fn end(mut self) {
        if let Some(d) = self.daemon.take() {
            d.shutdown();
        }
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

fn wait(c: &LocalClient, secs: u64, pred: impl FnMut(&StateDoc) -> bool) -> StateDoc {
    match c.wait_state(Duration::from_secs(secs), pred) {
        Some(d) => d,
        None => panic!("state not reached within {secs} s: {:#?}", c.state()),
    }
}

fn gcode(c: &LocalClient, line: &str) {
    c.call(Call::GcodeRun(GcodeRunParams { line: line.into() }))
        .unwrap();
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

fn subscribe_events(c: &LocalClient) {
    c.call(Call::Subscribe(TopicsParams {
        topics: vec![Topic::Event],
    }))
    .unwrap();
}

/// Heating with motion running, then `thread` fails: within `bound` of
/// virtual time the heater is off and stays off, the exit hook ran once
/// for that thread, and the latch is kept in the file.
fn a_failed_thread_halts(seed: u64, thread: &'static str) -> Duration {
    let dir = temp_dir();
    let r = Rig::new(seed, &dir, None);
    let c = r.client();
    wait(&c, 30, |d| d.summary == Summary::Idle);
    c.call(Call::MachineEnable).unwrap();
    c.call(Call::MachineHome(HomeParams::default())).unwrap();
    gcode(&c, "M104 S200");
    // A long move in flight on the command thread (not for the command
    // thread's own failure: the hook makes it panic at its next look at
    // the queue, which is after the move).
    let _mv = (thread != "daemon-command").then(|| {
        c.send(Call::GcodeRun(GcodeRunParams {
            line: "G1 X200 Y200 F600".into(),
        }))
    });
    let mut on = false;
    for _ in 0..40 {
        r.sleep(50);
        on |= r.heater_on();
    }
    assert!(on, "the heater never switched on");
    let t0 = r.clock.now();
    r.daemon.as_ref().unwrap().handle().inject_panic(thread);
    let mut took = None;
    for _ in 0..200 {
        if !r.fatal.lock().unwrap().is_empty() {
            took = Some(r.clock.elapsed(t0));
            break;
        }
        r.sleep(5);
    }
    let took = took.unwrap_or_else(|| panic!("{thread}: the exit hook never ran"));
    assert_eq!(*r.fatal.lock().unwrap(), vec![thread.to_string()]);
    assert!(r.daemon.as_ref().unwrap().handle().failed());
    // Off at once and off for good (bang-bang would switch it back on
    // within a second if the target were still set).
    for _ in 0..20 {
        assert!(!r.heater_on(), "{thread}: heater on after the failure");
        r.sleep(100);
    }
    let a = r.sim.lock().unwrap().as_ref().unwrap().toolhead();
    r.sleep(500);
    let b = r.sim.lock().unwrap().as_ref().unwrap().toolhead();
    assert_eq!(a, b, "{thread}: moved after the failure");
    let latch = std::fs::read_to_string(dir.join("estop-latched")).unwrap();
    assert!(latch.contains(thread), "{latch}");
    drop(c);
    r.end();
    let _ = std::fs::remove_dir_all(&dir);
    took
}

#[test]
fn a_panic_in_the_intake_thread_halts_the_machine_and_calls_the_exit_hook() {
    let took = a_failed_thread_halts(61, "daemon-intake");
    println!(
        "intake failure -> halted, exit hook: {:.1} ms virtual",
        took.as_secs_f64() * 1e3
    );
    assert!(took <= Duration::from_millis(100), "{took:?}");
}

#[test]
fn a_panic_in_the_command_thread_halts_the_machine_and_calls_the_exit_hook() {
    let took = a_failed_thread_halts(62, "daemon-command");
    println!(
        "command failure -> halted, exit hook: {:.1} ms virtual",
        took.as_secs_f64() * 1e3
    );
    assert!(took <= Duration::from_millis(100), "{took:?}");
}

#[test]
fn a_panic_in_the_publisher_thread_halts_the_machine_and_calls_the_exit_hook() {
    let took = a_failed_thread_halts(63, "daemon-publisher");
    // The publisher looks every 250 ms when nothing kicks it.
    assert!(took <= Duration::from_millis(350), "{took:?}");
}

#[test]
fn a_restart_after_an_estop_comes_up_latched_until_recover() {
    let dir = temp_dir();
    {
        let r = Rig::new(64, &dir, None);
        let c = r.client();
        wait(&c, 30, |d| d.summary == Summary::Idle);
        let e: EstopResult = serde_json::from_value(c.call(Call::Estop).unwrap()).unwrap();
        assert!(e.halted);
        drop(c);
        r.end();
    }
    assert!(dir.join("estop-latched").exists());
    let r = Rig::new(65, &dir, None);
    let c = r.client();
    subscribe_events(&c);
    let d = wait(&c, 30, |d| d.summary == Summary::Faulted);
    let m = d.machine.as_ref().unwrap();
    assert!(
        format!("{m:?}").contains("latched before the daemon restarted"),
        "{m:?}"
    );
    // Nothing but a recover is taken.
    assert!(c.call(Call::MachineEnable).is_err());
    let evs = events(&c);
    assert!(
        evs.iter()
            .any(|e| e.level == Level::Error && e.message.contains("restarted")),
        "{evs:?}"
    );
    c.call(Call::MachineRecover).unwrap();
    wait(&c, 5, |d| d.summary == Summary::Idle);
    assert!(!dir.join("estop-latched").exists());
    c.call(Call::MachineEnable).unwrap();
    drop(c);
    r.end();
    // And the next start is idle.
    let r = Rig::new(66, &dir, None);
    let c = r.client();
    wait(&c, 30, |d| d.summary == Summary::Idle);
    drop(c);
    r.end();
    let _ = std::fs::remove_dir_all(&dir);
}

fn fault(code: FaultCode, severity: Severity, detail: u32) -> Fault {
    Fault {
        source: FaultSource::Sensor(0),
        code,
        severity,
        tick: 0,
        detail,
    }
}

#[test]
fn a_thermal_fault_held_by_the_board_at_bring_up_latches_and_is_shown() {
    let dir = temp_dir();
    let r = Rig::new(
        67,
        &dir,
        Some(fault(FaultCode::OverTemp, Severity::StopMotion, 4000)),
    );
    let c = r.client();
    subscribe_events(&c);
    let d = wait(&c, 30, |d| d.summary == Summary::Faulted);
    let m = format!("{:?}", d.machine.as_ref().unwrap());
    assert!(m.contains("held at bring-up"), "{m}");
    let evs = events(&c);
    assert!(
        evs.iter()
            .any(|e| e.level == Level::Error && e.message.contains("held by the board")),
        "{evs:?}"
    );
    assert!(c.call(Call::MachineEnable).is_err());
    drop(c);
    r.end();
    // Still latched after a further restart (the board no longer holds
    // it: the first bring-up cleared it there).
    let r = Rig::new(68, &dir, None);
    let c = r.client();
    wait(&c, 30, |d| d.summary == Summary::Faulted);
    c.call(Call::MachineRecover).unwrap();
    wait(&c, 5, |d| d.summary == Summary::Idle);
    drop(c);
    r.end();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_restart_after_a_clean_exit_comes_up_idle_with_host_lost_as_a_warning() {
    let dir = temp_dir();
    let mut lost = fault(FaultCode::HostLost, Severity::Shutdown, 2000);
    lost.source = FaultSource::System;
    let r = Rig::new(69, &dir, Some(lost));
    let c = r.client();
    subscribe_events(&c);
    wait(&c, 30, |d| d.summary == Summary::Idle);
    let evs = events(&c);
    assert!(
        evs.iter().any(|e| e.level == Level::Warn),
        "the cleared HostLost is reported: {evs:?}"
    );
    assert!(!evs.iter().any(|e| e.level == Level::Error), "{evs:?}");
    c.call(Call::MachineEnable).unwrap();
    drop(c);
    r.end();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_estop_during_a_reconnect_is_logged_and_answered_pending() {
    let dir = temp_dir();
    let r = Rig::new(70, &dir, None);
    let c = r.client();
    let other = r.client();
    subscribe_events(&other);
    wait(&c, 30, |d| d.summary == Summary::Idle);
    // Look while the reconnect runs: the stop lands in the session's end,
    // the gap or the new bring-up.
    let rc = c.send(Call::SessionReconnect);
    let mut seen = Vec::new();
    for _ in 0..400 {
        let d = other.state().unwrap();
        if d.machine.is_none() {
            let e: EstopResult = serde_json::from_value(other.call(Call::Estop).unwrap()).unwrap();
            seen.push(e);
            break;
        }
        r.sleep(1);
    }
    let e = seen
        .pop()
        .expect("the reconnect never had a moment without a machine");
    assert!(!e.halted && e.pending, "{e:?}");
    let _ = c.wait(Some(rc), Duration::from_secs(30));
    let d = wait(&c, 30, |d| d.summary == Summary::Faulted);
    assert!(d.machine.is_some());
    let evs = events(&other);
    assert!(
        evs.iter()
            .any(|e| e.message.contains("emergency stop requested")
                && e.message.contains("halting the next machine")),
        "{evs:?}"
    );
    drop((c, other));
    r.end();
    let _ = std::fs::remove_dir_all(&dir);
}
